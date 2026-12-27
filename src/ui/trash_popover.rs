// Inspired by Purge TrashStore.swift (MIT, © 2026 Jithin Sabu).
// See THIRD_PARTY_LICENSES.md.
use super::{
    removal_dialog::{self, RemovalItem},
    review_widgets::size,
};
use crate::{
    i18n::{tr, tr_args},
    services::{trash_store, CleanProgress},
};
use gtk4::{glib, prelude::*};
use std::{cell::RefCell, rc::Rc, sync::Arc};

/// Construye el acceso a la papelera y sus acciones para consultar su contenido o vaciarla.
pub fn button(label: &gtk4::Label) -> gtk4::MenuButton {
    let button = gtk4::MenuButton::new();
    button.add_css_class("pc-trash-footer");
    let face = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let icon = gtk4::Image::from_icon_name("pc-user-trash-symbolic");
    icon.set_pixel_size(26);
    face.append(&icon);
    let info = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    info.set_hexpand(true);
    let title = gtk4::Label::new(Some(&tr(if crate::services::simulation::active() {
        "Papelera virtual"
    } else {
        "Trash"
    })));
    title.set_xalign(0.0);
    title.add_css_class("heading");
    info.append(&title);
    let stats = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    stats.add_css_class("caption");
    let count = gtk4::Label::new(None);
    stats.append(&count);
    label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    label.set_max_width_chars(1);
    label.set_hexpand(true);
    label.set_xalign(0.0);
    stats.append(label);
    info.append(&stats);
    face.append(&info);
    face.append(&gtk4::Image::from_icon_name("pan-up-symbolic"));
    // GIO cuenta las entradas sin recorrer de nuevo los directorios eliminados.
    let weak = button.downgrade();
    let serial = Rc::new(std::cell::Cell::new(0u64));
    let paint = Rc::new(move |items: usize| {
        if let Some(button) = weak.upgrade() {
            if items == 0 {
                button.add_css_class("pc-trash-empty");
                icon.set_icon_name(Some("pc-user-trash-symbolic"));
                count.set_text("");
            } else {
                button.remove_css_class("pc-trash-empty");
                icon.set_icon_name(Some("user-trash-full-symbolic"));
                count.set_text(&format!(
                    "{} ·",
                    tr_args(
                        if items == 1 {
                            "{count} item"
                        } else {
                            "{count} items"
                        },
                        &[("{count}", &items.to_string())]
                    )
                ));
            }
        }
    });
    let update = paint.clone();
    label.connect_label_notify(move |_| {
        if crate::services::simulation::active() {
            update(trash_store::virtual_stats().0);
            return;
        }
        let id = serial.get() + 1;
        serial.set(id);
        let serial = serial.clone();
        let update = update.clone();
        glib::spawn_future_local(async move {
            let file = gio::File::for_uri("trash:///");
            if let Ok(info) = file
                .query_info_future(
                    "trash::item-count",
                    gio::FileQueryInfoFlags::NONE,
                    glib::Priority::DEFAULT,
                )
                .await
            {
                if serial.get() == id && info.has_attribute("trash::item-count") {
                    update(info.attribute_uint32("trash::item-count") as usize);
                }
            }
        });
    });
    button.set_child(Some(&face));
    let popover = gtk4::Popover::new();
    popover.set_position(gtk4::PositionType::Top);
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    content.set_margin_top(16);
    content.set_margin_bottom(16);
    content.set_margin_start(16);
    content.set_margin_end(16);
    let total = gtk4::Label::new(Some(&tr("Measuring Trash…")));
    let heading = gtk4::Label::new(Some(&tr(if crate::services::simulation::active() {
        "Papelera virtual"
    } else {
        "Trash"
    })));
    heading.add_css_class("heading");
    content.append(&heading);
    content.append(&total);
    let open = gtk4::Button::with_label(&tr("Open Trash"));
    open.connect_clicked(|_| {
        let _ = gio::AppInfo::launch_default_for_uri("trash:///", None::<&gio::AppLaunchContext>);
    });
    if !crate::services::simulation::active() {
        content.append(&open);
    }
    let empty = gtk4::Button::with_label(&tr("Empty Trash"));
    content.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
    empty.add_css_class("flat");
    empty.add_css_class("error");
    content.append(&empty);
    popover.set_child(Some(&content));
    button.set_popover(Some(&popover));
    let entries = Rc::new(RefCell::new(Vec::new()));
    let snapshot = entries.clone();
    let empty_clone = empty.clone();
    let label = label.clone();
    let total_after = total.clone();
    let label_after = label.clone();
    let after = paint.clone();
    let revision = Rc::new(std::cell::Cell::new(0u64));
    let refresh: Rc<dyn Fn()> = Rc::new(move || {
        empty_clone.set_sensitive(false);
        total.set_text(&tr("Measuring Trash…"));
        let id = revision.get() + 1;
        revision.set(id);
        let revision = revision.clone();
        let paint = paint.clone();
        snapshot.borrow_mut().clear();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(trash_store::entries().map_err(|e| e.to_string()));
        });
        let (snapshot, total, empty, label) = (
            snapshot.clone(),
            total.clone(),
            empty_clone.clone(),
            label.clone(),
        );
        glib::spawn_future_local(async move {
            let result = rx.recv().await;
            if revision.get() != id {
                return;
            }
            match result {
                Ok(Ok(items)) => {
                    let bytes = size(items.iter().map(|i| i.bytes).sum());
                    total.set_text(&tr_args("{size} in Trash", &[("{size}", &bytes)]));
                    label.set_text(&bytes);
                    paint(items.len());
                    empty.set_sensitive(!items.is_empty());
                    snapshot.replace(items);
                }
                Ok(Err(e)) => {
                    total.set_text(&e);
                }
                Err(_) => {
                    total.set_text(&tr("Could not read Trash"));
                }
            }
        });
    });
    let refresh_on_show = refresh.clone();
    popover.connect_show(move |_| refresh_on_show());
    let weak = button.downgrade();
    empty.connect_clicked(move |_| {
        let Some(button) = weak.upgrade() else {
            return;
        };
        let parent = button.root().and_downcast::<gtk4::Window>();
        if let Some(main) = parent
            .as_ref()
            .and_then(|p| p.downcast_ref::<super::MainWindow>())
        {
            if main.operation_is_running() {
                main.show_operation_running_dialog();
                return;
            }
        }
        popover.popdown();
        let items = entries.borrow().clone();
        let cards = items
            .iter()
            .map(|i| RemovalItem {
                name: i.name.clone(),
                source: tr("Trash"),
                bytes: i.bytes,
                safe: false,
            })
            .collect();
        let entries = entries.clone();
        let after = after.clone();
        let total = total_after.clone();
        let label = label_after.clone();
        removal_dialog::present(
            &button,
            "Empty Trash",
            cards,
            false,
            &tr("Files will be permanently deleted. This cannot be undone."),
            move |picked| {
                let Some(picked) = picked else {
                    return;
                };
                let items = removal_dialog::pick(items, &picked);
                let progress = Arc::new(CleanProgress::default());
                let screen = super::clean_progress::CleanProgressWindow::show(
                    parent.as_ref(),
                    items.iter().map(|i| i.bytes).sum(),
                    items.len(),
                    progress.clone(),
                );
                let (tx, rx) = async_channel::bounded(1);
                std::thread::spawn(move || {
                    let _ = tx.send_blocking(trash_store::empty(&items, &progress));
                });
                glib::spawn_future_local(async move {
                    let result = rx
                        .recv()
                        .await
                        .unwrap_or_else(|e| trash_store::EmptyResult {
                            errors: vec![e.to_string()],
                            removed: Vec::new(),
                            bytes: 0,
                        });
                    screen.close().await;
                    // La papelera virtual puede contener miles de archivos de caché.
                    let removed: std::collections::HashSet<_> =
                        result.removed.into_iter().collect();
                    entries.borrow_mut().retain(|e| !removed.contains(&e.uri));
                    let remaining = entries.borrow().iter().map(|e| e.bytes).sum();
                    let bytes = size(remaining);
                    total.set_text(&tr_args("{size} in Trash", &[("{size}", &bytes)]));
                    label.set_text(&bytes);
                    after(entries.borrow().len());
                    let errors = result.errors;
                    if let Some(main) = parent.and_downcast::<super::MainWindow>() {
                        main.apply_emptied_trash(result.bytes, remaining);
                        main.record_cleanup_report(&format!(
                            "{}\n{}",
                            tr("Empty Trash"),
                            errors.join("\n")
                        ));
                        if !errors.is_empty() {
                            main.show_cleanup_report(&errors.join("\n"), true);
                        }
                    }
                });
            },
        );
    });
    button
}
