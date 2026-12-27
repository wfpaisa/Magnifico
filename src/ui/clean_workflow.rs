//! Revisión y ejecución compartidas para los inventarios de limpieza en caché.
use super::{
    clean_progress::CleanProgressWindow, clean_scan_store::CleanScanStore, removal_dialog,
};
use crate::{
    i18n::{tr, tr_args},
    models::{Safety, ScanResult},
    services::{
        clean_sources::{self, CleanItem, CleanPageKind},
        CleanOptions, CleanProgress, Cleaner,
    },
    storage::Storage,
};
use gtk4::prelude::*;
use libadwaita::prelude::*;
use std::sync::{atomic::Ordering, Arc};

type Selection = Vec<(CleanPageKind, Arc<CleanItem>)>;
const KINDS: [CleanPageKind; 3] = [
    CleanPageKind::AppCaches,
    CleanPageKind::DevTools,
    CleanPageKind::System,
];

/// La sugerencia excluye tareas externas y archivos en uso. Siguen disponibles
/// para la revisión manual en la sección correspondiente.
pub(super) fn recommended(item: &CleanItem) -> bool {
    item.safety == Safety::Safe && item.in_use.is_empty() && item.command.is_none()
}

/// Filtra los elementos aptos para el flujo de limpieza para no ejecutar objetivos bloqueados.
pub fn safe_items(store: &CleanScanStore) -> Selection {
    KINDS
        .into_iter()
        .flat_map(|kind| {
            store.items(kind).into_iter().flat_map(move |items| {
                items
                    .iter()
                    .filter(|i| recommended(i))
                    .map(|i| (kind, i.clone()))
                    .collect::<Vec<_>>()
            })
        })
        .collect()
}

/// Presenta los objetivos y el método de borrado para recoger la decisión del usuario antes de
/// limpiar.
pub fn confirm(
    window: &super::MainWindow,
    storage: Arc<Storage>,
    store: CleanScanStore,
    items: Selection,
    finished: impl FnOnce() + 'static,
) {
    if items.is_empty() {
        window.set_preparing_cleanup(false);
        let dialog = super::dialogs::message_dialog(
            Some(window.upcast_ref()),
            &tr("Nothing to Clean"),
            &tr("No safe items to clean."),
        );
        dialog.add_response("close", &tr("Close"));
        dialog.present();
        finished();
        return;
    }
    let window = window.clone();
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let settings = storage.get_settings();
        // Contar los archivos exactamente como lo hará el limpiador: una sola
        // vez, a partir de la selección combinada.
        let mut merged = ScanResult::new();
        merged.merge_many(items.iter().map(|(_, item)| item.scan.clone()));
        let over_limit = crate::services::trash_entries(&merged) > crate::services::TRASH_MAX_FILES;
        let exceptions = settings.removal_method == crate::models::RemovalMethod::Trash
            && !over_limit
            && Cleaner::bypasses_trash(&merged, settings.secure_browser_data);
        let trash = settings.removal_method == crate::models::RemovalMethod::Trash
            && !exceptions
            && items.iter().all(|(_, i)| i.command.is_none())
            && !over_limit;
        let cards = items
            .iter()
            .map(|(_, item)| removal_dialog::RemovalItem {
                name: tr(&item.title),
                source: item
                    .command
                    .as_ref()
                    .map(|c| {
                        format!(
                            "{} {}\n{}",
                            c.program,
                            c.args.join(" "),
                            if c.admin {
                                tr("Administrator approval is required.")
                            } else {
                                String::new()
                            }
                        )
                    })
                    .unwrap_or_else(|| {
                        item.scan
                            .files
                            .iter()
                            .filter_map(|f| f.path.parent())
                            .collect::<std::collections::BTreeSet<_>>()
                            .iter()
                            .take(8)
                            .map(|p| super::review_widgets::home_path(p))
                            .collect::<Vec<_>>()
                            .join("\n")
                    }),
                bytes: item.bytes,
                safe: recommended(item),
            })
            .collect();
        let mut notice = String::new();
        if items.iter().any(|(_, i)| i.command.is_some()) {
            notice = tr("Commands remove data directly. Administrator approval may be required.");
        }
        if !merged.is_empty() {
            if !notice.is_empty() {
                notice.push_str("\n\n");
            }
            notice.push_str(&tr(if exceptions {
                "Some files will bypass the Trash and cannot be restored."
            } else if !over_limit && settings.removal_method == crate::models::RemovalMethod::Trash
            {
                "Files can be restored from the trash. Space is freed only when you empty it"
            } else {
                "Files will be permanently deleted. This cannot be undone."
            }));
        }
        // Un programa trabaja dentro de estos archivos: se avisa, pero el usuario decide.
        for (_, item) in items.iter().filter(|(_, i)| !i.in_use.is_empty()) {
            notice.push_str("\n\n");
            notice.push_str(&tr_args(
                "{title} is in use by {programs}. If you delete it, that program may fail.",
                &[
                    ("{title}", &tr(&item.title)),
                    ("{programs}", &item.in_use.join(", ")),
                ],
            ));
        }
        let options = CleanOptions {
            max_files_per_operation: settings.max_files_per_operation,
            max_size_per_operation: settings.max_size_per_operation,
            // El diálogo dijo «permanentemente»: mantenerlo así aunque el
            // usuario desmarque elementos hasta que el resto quepa en la papelera.
            removal_method: if over_limit
                && settings.removal_method == crate::models::RemovalMethod::Trash
            {
                crate::models::RemovalMethod::Permanent
            } else {
                settings.removal_method
            },
            secure_browser_data: settings.secure_browser_data,
        };
        let _ = tx.send_blocking((items, cards, trash, notice, options));
    });
    glib::spawn_future_local(async move {
        let prepared = rx.recv().await;
        window.set_preparing_cleanup(false);
        let Ok((items, cards, trash, notice, options)) = prepared else {
            finished();
            return;
        };
        removal_dialog::present(
            &window.clone(),
            "Confirm Cleanup",
            cards,
            trash,
            &notice,
            move |picked| {
                if let Some(picked) = picked {
                    let items = removal_dialog::pick(items, &picked);
                    execute(window, store, items, options, finished);
                } else {
                    finished();
                }
            },
        );
    });
}

/// Ejecuta los objetivos confirmados y distribuye sus resultados para actualizar las vistas
/// compartidas.
fn execute(
    window: super::MainWindow,
    store: CleanScanStore,
    items: Selection,
    options: CleanOptions,
    finished: impl FnOnce() + 'static,
) {
    run(window, store, items, options, Box::new(finished));
}

/// Coordina la limpieza y su reintento autorizado; utiliza un receptor concreto para evitar la
/// instanciación recursiva ilimitada que produciría un receptor genérico.
fn run(
    window: super::MainWindow,
    store: CleanScanStore,
    items: Selection,
    options: CleanOptions,
    finished: Box<dyn FnOnce()>,
) {
    let retry_items = items.clone();
    let progress = Arc::new(CleanProgress::default());
    let mut progress_window = CleanProgressWindow::show(
        Some(window.upcast_ref()),
        items.iter().map(|(_, i)| i.bytes).sum(),
        items
            .iter()
            .map(|(_, i)| i.scan.file_count + usize::from(i.command.is_some()))
            .sum(),
        progress.clone(),
    );
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        // La combinación elimina duplicados de cada archivo, así que también debe
        // ejecutarse fuera del hilo de GTK.
        let mut scan = ScanResult::new();
        scan.merge_many(items.iter().map(|(_, item)| item.scan.clone()));
        clean_sources::revalidate_versions(&mut scan);
        let cancel = progress.cancelled.clone();
        let mut result = Cleaner::with_options_and_cancellation(options, cancel.clone())
            .with_progress(progress.clone())
            .clean(&scan);
        let mut completed = Vec::new();
        let mut errors = Vec::new();
        for (_, item) in &items {
            if result.cancelled || result.blocked_reason.is_some() || cancel.load(Ordering::Relaxed)
            {
                break;
            }
            if let Some(command) = &item.command {
                match clean_sources::run_command(command) {
                    Ok(_) => {
                        progress.bytes_done.fetch_add(item.bytes, Ordering::Relaxed);
                        progress.files_done.fetch_add(1, Ordering::Relaxed);
                        result.bytes_freed = result.bytes_freed.saturating_add(item.bytes);
                        completed.push(item.title.clone());
                    }
                    Err(error) => errors.push(format!("{}: {}", item.title, error)),
                }
            }
        }
        result.cancelled |= cancel.load(Ordering::Relaxed);
        let mut report = tr_args(
            "Freed {size} from selected files.",
            &[("{size}", &result.formatted_bytes_freed())],
        );
        if result.files_trashed > 0 {
            report.push_str(&tr_args(
                "\n{count} files were moved to the trash. Their space is freed when you empty it.",
                &[("{count}", &crate::i18n::format_count(result.files_trashed))],
            ));
        }
        for title in &completed {
            report.push_str(&format!(
                "\n{}",
                tr_args("Completed: {title}", &[("{title}", &tr(title))])
            ));
        }
        if result.cancelled {
            report.push_str(&format!("\n{}", tr("Cleaning cancelled.")));
        }
        if let Some(reason) = &result.blocked_reason {
            report.push_str(&format!("\n{reason}"));
        }
        for (path, reason) in result.failed.iter().chain(result.skipped.iter()) {
            report.push_str(&format!("\n{}: {}", path.display(), reason));
        }
        for error in &errors {
            report.push_str(&format!("\n{error}"));
        }
        let warning = !errors.is_empty()
            || !result.failed.is_empty()
            || !result.skipped.is_empty()
            || result.blocked_reason.is_some();
        let _ = tx.send_blocking((result, completed, report, warning));
    });
    glib::spawn_future_local(async move {
        let received = rx.recv().await;
        progress_window.work_finished();
        if let Ok((mut result, completed, report, warning)) = received {
            let blocked = result.blocked_reason.clone();
            let retry_paths = if result.cancelled {
                Default::default()
            } else {
                std::mem::take(&mut result.files_no_trash_space)
            };
            let mut update = crate::services::removal_update::RemovalUpdate::from(&result);
            update.commands = completed.clone();
            if window.root().is_some() {
                window.apply_removed(update).await;
            } else {
                store.apply_cleaned(result, completed).await;
            }
            progress_window.close().await;
            window.record_cleanup_report(&report);
            window.show_cleanup_report(&report, warning);
            if let Some(reason) = &blocked {
                let retry_window = window.clone();
                let retry_store = store.clone();
                // Nada se borró cuando los límites lo detuvieron, así que es
                // seguro volver a ejecutar la misma selección sin ellos.
                let allow: Box<dyn Fn()> = Box::new(move || {
                    let unlimited = CleanOptions {
                        max_files_per_operation: usize::MAX,
                        max_size_per_operation: u64::MAX,
                        ..options
                    };
                    run(
                        retry_window.clone(),
                        retry_store.clone(),
                        retry_items.clone(),
                        unlimited,
                        Box::new(|| {}),
                    );
                });
                window.show_blocked_dialog(reason, Some(allow));
            } else if !retry_paths.is_empty()
                && options.removal_method == crate::models::RemovalMethod::Trash
            {
                // El disco está lleno: con permiso, se borra sin papelera lo que quedó.
                if super::dialogs::confirm_delete_without_trash(&window, retry_paths.len(), None)
                    .await
                {
                    // Los comandos ya corrieron; solo se reintentan los archivos que quedaron.
                    let remaining: Selection = retry_items
                        .into_iter()
                        .filter(|(_, item)| item.command.is_none())
                        .filter_map(|(key, item)| {
                            let mut item = (*item).clone();
                            item.scan.retain_trash_retry(&retry_paths);
                            item.bytes = item.scan.total_size;
                            (!item.scan.is_empty()).then(|| (key, Arc::new(item)))
                        })
                        .collect();
                    if !remaining.is_empty() {
                        let permanent = CleanOptions {
                            removal_method: crate::models::RemovalMethod::Permanent,
                            ..options
                        };
                        run(
                            window.clone(),
                            store.clone(),
                            remaining,
                            permanent,
                            Box::new(|| {}),
                        );
                    }
                }
            }
        } else {
            progress_window.close().await;
        }
        window.save_scan_summary();
        finished();
    });
}
