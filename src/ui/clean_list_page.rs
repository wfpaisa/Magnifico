// Adapted from Purge GeneralModeView.swift, DevModeView.swift, ScanListRow.swift,
// SafetyFilterBar.swift, FilterChip.swift and PageHeaderActionBar.swift.
// MIT, © 2026 Jithin Sabu — https://github.com/jithin-sabu/purge-app.
// See THIRD_PARTY_LICENSES.md.
use super::{
    clean_scan_store::{CleanScanStore, Inventory},
    clean_workflow::recommended,
    purge_widgets::{self as widgets, BadgeKind},
};
use crate::{
    i18n::{format_count, tr, tr_args},
    services::clean_sources::{CleanItem, CleanPageKind},
    storage::Storage,
};
use gtk4::{glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
};

#[derive(Clone)]
pub struct CleanListPage(Rc<Page>);
struct Page {
    widget: gtk4::Box,
    loader: super::scan_loading::ScanLoading,
    subtitle: gtk4::Label,
    /// Indicador giratorio y «Analizando…» sobre la lista mientras se ejecuta un análisis.
    busy: gtk4::Box,
    busy_spinner: super::cleanup_fx::Spinner,
    scan: gtk4::Button,
    clean: gtk4::Button,
    clean_label: gtk4::Label,
    chips: gtk4::Box,
    select_all: gtk4::CheckButton,
    list: gtk4::Box,
    status: gtk4::Label,
    kind: CleanPageKind,
    storage: Arc<Storage>,
    items: RefCell<Vec<(Arc<CleanItem>, bool)>>,
    filter: Cell<usize>,
    by_name: Cell<bool>,
    syncing: Cell<bool>,
    loading: Cell<bool>,
    cleaning: Cell<bool>,
    scanned: Cell<bool>,
    generation: Cell<u64>,
    dirty: Cell<bool>,
    store: CleanScanStore,
    snapshot: RefCell<Option<Inventory>>,
}

impl CleanListPage {
    /// Devuelve el contenedor visual para integrar este componente en la interfaz.
    pub fn widget(&self) -> &gtk4::Box {
        &self.0.widget
    }
    /// Consulta si hay una operación activa para impedir que se solapen tareas incompatibles.
    pub fn operation_is_running(&self) -> bool {
        self.0.cleaning.get()
    }
    /// Inicializa el estado y las dependencias de este componente para gestionar la lista de
    /// objetivos limpiables.
    pub fn new(kind: CleanPageKind, storage: Arc<Storage>, store: CleanScanStore) -> Self {
        let widget = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        widget.add_css_class("pc-overview");
        widget.add_css_class("pc-clean-list");
        let subtitle = gtk4::Label::new(Some(&tr("Scanning…")));
        let scan = gtk4::Button::new();
        scan.add_css_class("pc-secondary-button");
        let scan_content = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        scan_content.append(&gtk4::Image::from_icon_name("pc-view-refresh-symbolic"));
        scan_content.append(&gtk4::Label::new(Some(&tr("Scan"))));
        scan.set_child(Some(&scan_content));
        let clean = gtk4::Button::new();
        clean.add_css_class("pc-primary");
        let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        content.append(&super::cleanup_fx::bolt_icon(18));
        let clean_label = gtk4::Label::new(None);
        content.append(&clean_label);
        clean.set_child(Some(&content));
        clean.set_sensitive(false);
        let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        actions.set_valign(gtk4::Align::Start);
        actions.append(&scan);
        actions.append(&clean);
        widget.append(&widgets::page_header(kind.title(), &subtitle, &actions));
        let chips = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        widget.append(&chips);
        let controls = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        let select_all = gtk4::CheckButton::with_label(&tr("Select All"));
        select_all.set_hexpand(true);
        controls.append(&select_all);
        let recommend_button = gtk4::Button::with_label(&tr("Select recommended"));
        recommend_button.add_css_class("flat");
        controls.append(&recommend_button);
        let sort = gtk4::DropDown::from_strings(&[&tr("Largest"), &tr("Name")]);
        sort.add_css_class("pc-sort");
        controls.append(&sort);
        widget.append(&controls);
        let busy = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        busy.set_visible(false);
        let busy_spinner = super::cleanup_fx::Spinner::new(20);
        busy.append(busy_spinner.widget());
        let busy_label = gtk4::Label::new(Some(&tr("Scanning…")));
        busy_label.add_css_class("pc-secondary");
        busy.append(&busy_label);
        widget.append(&busy);
        let status = gtk4::Label::new(None);
        status.set_wrap(true);
        status.set_xalign(0.0);
        status.add_css_class("pc-secondary");
        widget.append(&status);
        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        scroll.set_vexpand(true);
        let list = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        scroll.set_child(Some(&list));
        widget.append(&scroll);
        let loader = super::scan_loading::ScanLoading::wrap(&widget, kind.title());
        let page = Self(Rc::new(Page {
            widget,
            loader,
            subtitle,
            busy,
            busy_spinner,
            scan,
            clean,
            clean_label,
            chips,
            select_all,
            list,
            status,
            kind,
            storage,
            items: RefCell::new(Vec::new()),
            filter: Cell::new(if kind == CleanPageKind::AppCaches {
                1
            } else {
                0
            }),
            by_name: Cell::new(false),
            syncing: Cell::new(false),
            loading: Cell::new(false),
            cleaning: Cell::new(false),
            scanned: Cell::new(false),
            generation: Cell::new(0),
            dirty: Cell::new(true),
            store: store.clone(),
            snapshot: RefCell::new(None),
        }));
        let weak = Rc::downgrade(&page.0);
        page.0.scan.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                Self(p).refresh();
            }
        });
        let weak = Rc::downgrade(&page.0);
        page.0.clean.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                Self(p).confirm_clean();
            }
        });
        let weak = Rc::downgrade(&page.0);
        recommend_button.connect_clicked(move |_| {
            if let Some(p) = weak.upgrade() {
                if p.cleaning.get() || p.loading.get() {
                    return;
                }
                for (item, selected) in p.items.borrow_mut().iter_mut() {
                    if matches_filter(item, p.filter.get()) {
                        *selected = recommended(item);
                    }
                }
                Self(p).render_rows();
            }
        });
        let weak = Rc::downgrade(&page.0);
        page.0.select_all.connect_toggled(move |check| {
            if let Some(p) = weak.upgrade() {
                if p.syncing.get() {
                    return;
                }
                for (item, selected) in p.items.borrow_mut().iter_mut() {
                    if matches_filter(item, p.filter.get()) {
                        *selected = check.is_active();
                    }
                }
                Self(p).render_rows();
            }
        });
        let weak = Rc::downgrade(&page.0);
        sort.connect_selected_notify(move |sort| {
            if let Some(p) = weak.upgrade() {
                p.by_name.set(sort.selected() == 1);
                Self(p).render_rows();
            }
        });
        let weak = Rc::downgrade(&page.0);
        page.0.widget.connect_map(move |_| {
            if let Some(p) = weak.upgrade() {
                p.store.request(p.kind, false);
                Self(p).sync_store();
            }
        });
        let weak = Rc::downgrade(&page.0);
        store.subscribe(move |kind| {
            if let Some(p) = weak.upgrade() {
                if p.kind == kind {
                    Self(p).sync_store();
                }
            }
        });
        page.sync_store();
        page
    }
    /// Actualiza la vista con el estado disponible para mantener la información mostrada al
    /// día.
    pub fn refresh(&self) {
        if !self.0.cleaning.get() {
            self.0.store.request(self.0.kind, true);
        }
    }
    /// Sincroniza los controles con las operaciones activas para impedir limpiezas
    /// concurrentes.
    fn sync_busy(&self) {
        let p = &self.0;
        let busy = p.loading.get() && !p.cleaning.get();
        p.busy.set_visible(busy);
        p.busy_spinner.set_spinning(busy);
    }
    /// Sincroniza la página con el inventario compartido para reutilizar los resultados del
    /// análisis.
    fn sync_store(&self) {
        let p = &self.0;
        p.loading.set(p.store.loading(p.kind));
        self.sync_busy();
        let failed = p.store.failed(p.kind);
        p.loader
            .set_loading(!failed && p.store.items(p.kind).is_none(), p.kind.title());
        if failed {
            p.items.borrow_mut().clear();
            p.snapshot.take();
            p.scanned.set(false);
            p.dirty.set(true);
        }
        if let Some(items) = p.store.items(p.kind) {
            let changed = p
                .snapshot
                .borrow()
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, &items));
            if changed {
                p.dirty.set(true);
                *p.items.borrow_mut() = items
                    .iter()
                    .cloned()
                    .map(|item| {
                        let selected = initially_selected(p.kind, &item);
                        (item, selected)
                    })
                    .collect();
                *p.snapshot.borrow_mut() = Some(items);
                p.scanned.set(true);
            }
        }
        p.scan.set_sensitive(!p.loading.get() && !p.cleaning.get());
        if p.loading.get() {
            p.subtitle.set_text(&tr("Scanning…"));
        }
        if !p.widget.is_mapped() && p.dirty.get() {
            super::selection_bus::report(
                p.kind.index(),
                0,
                p.items.borrow().iter().map(|(i, _)| i.bytes).sum(),
            );
            return;
        }
        if p.dirty.get() || p.chips.first_child().is_none() {
            self.render();
        } else {
            self.update_selection();
        }
    }
    /// Reconstruye la presentación a partir del estado actual para reflejar los datos
    /// disponibles.
    fn render(&self) {
        let p = &self.0;
        if !p.widget.is_mapped() {
            return;
        }
        p.dirty.set(false);
        p.syncing.set(true);
        let mut first: Option<gtk4::ToggleButton> = None;
        let mut child = p.chips.first_child();
        for (index, (icon, title)) in [
            ("pc-view-grid-symbolic", "All"),
            ("pc-emblem-ok-symbolic", "Safe to Clean"),
            ("pc-dialog-question-symbolic", "Check First"),
        ]
        .into_iter()
        .enumerate()
        {
            let count = p
                .items
                .borrow()
                .iter()
                .filter(|(i, _)| matches_filter(i, index))
                .count();
            let chip = if let Some(existing) = child.take() {
                child = existing.next_sibling();
                existing.downcast::<gtk4::ToggleButton>().unwrap()
            } else {
                let chip = widgets::filter_chip(icon, title, count, false);
                if let Some(first) = &first {
                    chip.set_group(Some(first));
                }
                if index == 2 {
                    chip.add_css_class("pc-check");
                }
                let weak = Rc::downgrade(p);
                chip.connect_toggled(move |chip| {
                    if let Some(p) = weak.upgrade() {
                        if chip.is_active() && !p.syncing.get() {
                            p.filter.set(index);
                            Self(p).render_rows();
                        }
                    }
                });
                p.chips.append(&chip);
                chip
            };
            if first.is_none() {
                first = Some(chip.clone());
            }
            if let Some(label) = chip
                .child()
                .and_downcast::<gtk4::Box>()
                .and_then(|content| content.last_child())
                .and_downcast::<gtk4::Label>()
            {
                label.set_text(&tr_args(
                    "{label} {count}",
                    &[("{label}", &tr(title)), ("{count}", &format_count(count))],
                ));
            }
            chip.set_active(p.filter.get() == index);
        }
        p.syncing.set(false);
        self.render_rows();
    }
    /// Regenera las filas visibles para reflejar los filtros y la selección actuales.
    fn render_rows(&self) {
        let p = &self.0;
        let generation = p.generation.get().wrapping_add(1);
        p.generation.set(generation);
        while let Some(child) = p.list.first_child() {
            p.list.remove(&child);
        }
        if p.loading.get() && !p.scanned.get() {
            self.update_selection();
            return;
        }
        let items = p.items.borrow();
        let mut indices: Vec<_> = (0..items.len())
            .filter(|&i| matches_filter(&items[i].0, p.filter.get()))
            .collect();
        indices.sort_by(|&a, &b| {
            if p.by_name.get() {
                tr(&items[a].0.title)
                    .to_lowercase()
                    .cmp(&tr(&items[b].0.title).to_lowercase())
            } else {
                items[b]
                    .0
                    .bytes
                    .cmp(&items[a].0.bytes)
                    .then_with(|| items[a].0.title.cmp(&items[b].0.title))
            }
        });
        drop(items);
        self.update_selection();
        let weak = Rc::downgrade(p);
        glib::spawn_future_local(async move {
            for (position, index) in indices.into_iter().enumerate() {
                if position % 24 == 0 {
                    glib::timeout_future(std::time::Duration::from_millis(1)).await;
                }
                let Some(p) = weak.upgrade() else {
                    return;
                };
                if p.generation.get() != generation {
                    return;
                }
                let (item, selected) = p.items.borrow()[index].clone();
                let check = gtk4::CheckButton::new();
                check.set_active(selected);
                check.set_valign(gtk4::Align::Center);
                check.set_tooltip_text(Some(&tr(&item.title)));
                let icon = item_icon(&item);
                let description = if item.in_use.is_empty() {
                    tr(item.explanation)
                } else {
                    format!("{} {}", tr(item.explanation), in_use_text(&item.in_use))
                };
                let card = widgets::item_card(
                    Some(&check),
                    &icon,
                    &item.title,
                    &description,
                    &size(item.bytes),
                    None,
                );
                card.button.add_css_class("pc-clean-item");
                if item.command.is_none() {
                    let target = item.clone();
                    super::file_actions::path_clicks(&card.button, move || {
                        super::file_actions::common_folder(
                            target
                                .scan
                                .files
                                .iter()
                                .chain(&target.scan.directories)
                                .map(|f| f.path.as_path()),
                        )
                    });
                }
                card.description
                    .set_ellipsize(gtk4::pango::EllipsizeMode::None);
                card.description.set_wrap(true);
                card.description
                    .set_wrap_mode(gtk4::pango::WrapMode::WordChar);
                card.description.set_max_width_chars(80);
                // Conserva el componente de la vista general, pero coloca el tamaño y la
                // insignia de seguridad de esta lista juntos en el borde final, como en Purge.
                if let Some(content) = card.button.child().and_downcast::<gtk4::Box>() {
                    content.remove(&card.percent);
                    content.remove(&card.size);
                    let trailing = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
                    trailing.set_valign(gtk4::Align::Center);
                    trailing.set_halign(gtk4::Align::End);
                    trailing.append(&card.size);
                    let badge = widgets::badge(if recommended(&item) {
                        BadgeKind::Safe
                    } else {
                        BadgeKind::Check
                    });
                    badge.set_halign(gtk4::Align::End);
                    trailing.append(&badge);
                    content.append(&trailing);
                }
                let toggle = check.clone();
                card.button
                    .connect_clicked(move |_| toggle.set_active(!toggle.is_active()));
                let weak = Rc::downgrade(&p);
                check.connect_toggled(move |check| {
                    if let Some(p) = weak.upgrade() {
                        p.items.borrow_mut()[index].1 = check.is_active();
                        Self(p).update_selection();
                    }
                });
                p.list.append(&card.button);
            }
        });
    }
    /// Recalcula la selección visible y su espacio para mantener correctos los indicadores y la
    /// acción de limpieza.
    fn update_selection(&self) {
        let p = &self.0;
        p.list.set_sensitive(!p.loading.get() && !p.cleaning.get());
        p.chips.set_sensitive(!p.loading.get() && !p.cleaning.get());
        let items = p.items.borrow();
        let summary = selection_summary(&items, p.filter.get());
        super::selection_bus::report(
            match p.kind {
                CleanPageKind::AppCaches => 0,
                CleanPageKind::DevTools => 1,
                CleanPageKind::System => 2,
            },
            summary.selected_bytes,
            summary.bytes,
        );
        p.clean_label.set_text(&tr_args(
            "Clean Selected ({size})",
            &[("{size}", &size(summary.selected_bytes))],
        ));
        p.clean
            .set_sensitive(summary.selected_count > 0 && !p.loading.get() && !p.cleaning.get());
        p.select_all
            .set_sensitive(summary.count > 0 && !p.loading.get() && !p.cleaning.get());
        p.syncing.set(true);
        p.select_all
            .set_active(summary.count > 0 && summary.selected_count == summary.count);
        p.select_all
            .set_inconsistent(summary.selected_count > 0 && summary.selected_count < summary.count);
        p.syncing.set(false);
        if p.loading.get() {
            p.status.set_visible(false);
        }
        if !p.loading.get() {
            p.subtitle.set_text(&tr_args(
                "{count} items · {size} recoverable",
                &[
                    ("{count}", &format_count(summary.count)),
                    ("{size}", &size(summary.bytes)),
                ],
            ));
            p.status.set_visible(summary.count == 0);
            p.status.set_text(&tr(if p.store.failed(p.kind) {
                "Scan could not finish. Try scanning again."
            } else if summary.count == 0 {
                if items.is_empty() {
                    "No cleanable items found. Scan again to check for changes."
                } else {
                    "No items match this filter."
                }
            } else {
                ""
            }));
        }
    }
    /// Recupera la ventana contenedora para presentar confirmaciones y publicar resultados.
    fn window(&self) -> Option<crate::ui::MainWindow> {
        self.0
            .widget
            .root()
            .and_downcast::<gtk4::Window>()
            .and_downcast::<crate::ui::MainWindow>()
    }
    /// Recoge los elementos marcados que siguen visibles según el filtro activo.
    pub(super) fn selection(&self) -> Vec<(CleanPageKind, Arc<CleanItem>)> {
        self.0
            .items
            .borrow()
            .iter()
            .filter(|(i, s)| *s && matches_filter(i, self.0.filter.get()))
            .map(|(i, _)| (self.0.kind, i.clone()))
            .collect()
    }

    /// Vacía la selección local cuando se limpia la bandeja compartida.
    pub(super) fn clear_selection(&self) {
        for (_, selected) in self.0.items.borrow_mut().iter_mut() {
            *selected = false;
        }
        self.0.dirty.set(true);
        if self.0.widget.is_mapped() {
            self.render();
        } else {
            self.update_selection();
        }
    }

    /// Revisa la selección y abre su confirmación antes de ejecutar la limpieza.
    fn confirm_clean(&self) {
        if let Some(window) = self.window() {
            if window.operation_is_running() {
                window.show_operation_running_dialog();
                return;
            }
        }
        let Some(window) = self.window() else {
            return;
        };
        let items = self.selection();
        self.0.cleaning.set(true);
        self.sync_busy();
        self.0.scan.set_sensitive(false);
        self.update_selection();
        let page = self.clone();
        super::clean_workflow::confirm(
            &window,
            self.0.storage.clone(),
            self.0.store.clone(),
            items,
            move || {
                page.0.cleaning.set(false);
                page.sync_busy();
                page.0.scan.set_sensitive(true);
                page.update_selection();
            },
        );
    }
}
/// Aviso para un elemento que un programa tiene abierto, por ejemplo una terminal en el
/// proyecto.
pub fn in_use_text(programs: &[String]) -> String {
    tr_args(
        "In use by {programs}. Close it before cleaning so it does not fail.",
        &[("{programs}", &programs.join(", "))],
    )
}
/// Selecciona inicialmente solo las cachés consideradas seguras para dejar el resto a revisión
/// del usuario.
fn initially_selected(kind: CleanPageKind, item: &CleanItem) -> bool {
    kind == CleanPageKind::AppCaches && recommended(item)
}
#[derive(Debug, Default, PartialEq)]
struct SelectionSummary {
    count: usize,
    bytes: u64,
    selected_count: usize,
    selected_bytes: u64,
}
/// Calcula los elementos y bytes seleccionados del filtro vigente para que el resumen coincida
/// con la limpieza.
fn selection_summary(items: &[(Arc<CleanItem>, bool)], filter: usize) -> SelectionSummary {
    let mut summary = SelectionSummary::default();
    for (item, selected) in items
        .iter()
        .filter(|(item, _)| matches_filter(item, filter))
    {
        summary.count += 1;
        summary.bytes += item.bytes;
        if *selected {
            summary.selected_count += 1;
            summary.selected_bytes += item.bytes;
        }
    }
    summary
}

/// Evalúa el filtro de la vista para incluir únicamente los elementos que corresponden a la
/// selección visible.
fn matches_filter(item: &CleanItem, filter: usize) -> bool {
    filter == 0 || (filter == 1) == recommended(item)
}
/// Calcula o presenta el tamaño de los datos para informar del espacio que ocupan.
fn size(bytes: u64) -> String {
    bytesize::ByteSize(bytes).to_string()
}

/// Resuelve el icono del objetivo para reconocer su aplicación o categoría en la lista.
fn item_icon(item: &CleanItem) -> gtk4::Box {
    let container = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    container.set_valign(gtk4::Align::Center);
    container.set_size_request(28, 28);
    let theme = gtk4::IconTheme::for_display(&gtk4::gdk::Display::default().unwrap());
    let real = item.app_icons.iter().find(|name| theme.has_icon(name));
    let fallback = match item.key {
        "updater" => "pc-folder-download-symbolic",
        "unknown" | "generic-cache" | "sensitive-cache" => "pc-folder-saved-search-symbolic",
        "journal" => "pc-text-x-generic-symbolic",
        "kernels" => "pc-computer-symbolic",
        "browser" => "pc-web-browser-symbolic",
        _ => "pc-package-x-generic-symbolic",
    };
    let image = gtk4::Image::from_icon_name(match real {
        Some(name) => name.as_str(),
        None if matches!(item.key, "unknown" | "generic-cache") => "pc-folder-unknown-symbolic",
        None => fallback,
    });
    image.set_pixel_size(28);
    container.append(&image);
    container
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Safety;
    /// Construye un candidato de prueba para verificar los filtros y la selección de limpieza.
    fn item(safety: Safety, bytes: u64) -> Arc<CleanItem> {
        Arc::new(CleanItem {
            key: "generic-cache",
            title: "App".into(),
            explanation: "",
            icon: "pc-folder-symbolic",
            app_icons: Vec::new(),
            safety,
            bytes,
            scan: crate::models::ScanResult::new(),
            command: None,
            in_use: Vec::new(),
        })
    }
    #[test]
    fn running_programs_require_review_even_for_safe_caches() {
        let mut entry = item(Safety::Safe, 100);
        Arc::make_mut(&mut entry).in_use.push("browser".into());
        assert!(!initially_selected(CleanPageKind::AppCaches, &entry));
        assert!(matches_filter(&entry, 2));
        assert!(!recommended(&entry));
    }

    /// Verifica que cambiar el filtro actualiza recuentos, bytes y selección de limpieza.
    #[test]
    fn changing_filter_changes_counts_recoverable_bytes_and_clean_selection() {
        let items = vec![
            (item(Safety::Safe, 100), true),
            (item(Safety::Safe, 200), false),
            (item(Safety::ReviewFirst, 400), false),
        ];
        assert_eq!(
            selection_summary(&items, 1),
            SelectionSummary {
                count: 2,
                bytes: 300,
                selected_count: 1,
                selected_bytes: 100
            }
        );
        assert_eq!(
            selection_summary(&items, 2),
            SelectionSummary {
                count: 1,
                bytes: 400,
                selected_count: 0,
                selected_bytes: 0
            }
        );
        assert_eq!(
            selection_summary(&items, 0),
            SelectionSummary {
                count: 3,
                bytes: 700,
                selected_count: 1,
                selected_bytes: 100
            }
        );
    }
    /// Verifica que solo las cachés seguras de aplicaciones empiezan seleccionadas.
    #[test]
    fn only_safe_app_caches_start_selected() {
        let safe = item(Safety::Safe, 1);
        let check = item(Safety::ReviewFirst, 1);
        for kind in [
            CleanPageKind::AppCaches,
            CleanPageKind::DevTools,
            CleanPageKind::System,
        ] {
            assert_eq!(
                initially_selected(kind, &safe),
                kind == CleanPageKind::AppCaches
            );
            assert!(!initially_selected(kind, &check));
        }
    }
}
