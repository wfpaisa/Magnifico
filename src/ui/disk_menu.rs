//! Menú de la barra lateral para elegir qué disco se analiza: todos (por defecto) o uno.

use super::review_widgets::size;
use crate::i18n::{tr, tr_args};
use crate::services::disk_scope::{self, Disk};
use gtk4::glib;
use gtk4::prelude::*;

/// Crea el botón del menú. `on_select` recibe el dispositivo elegido, o `None` para todos.
pub fn button(on_select: impl Fn(Option<String>) + 'static) -> gtk4::MenuButton {
    let button = gtk4::MenuButton::new();
    button.set_icon_name("pc-drive-harddisk-symbolic");
    button.add_css_class("flat");
    button.add_css_class("pc-disk-menu");
    button.set_valign(gtk4::Align::Center);
    let popover = gtk4::Popover::new();
    popover.add_css_class("pc-disk-popover");
    let list = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    list.set_margin_top(6);
    list.set_margin_bottom(6);
    list.set_margin_start(6);
    list.set_margin_end(6);
    popover.set_child(Some(&list));
    button.set_popover(Some(&popover));
    update_tooltip(&button, &disk_scope::disks());

    let on_select = std::rc::Rc::new(on_select);
    let weak = button.downgrade();
    // Los discos se leen cada vez que se abre, por si se conectó o desconectó alguno.
    popover.connect_show(move |popover| {
        let Some(button) = weak.upgrade() else {
            return;
        };
        let disks = disk_scope::disks();
        fill(&list, popover, &button, &disks, on_select.clone());
    });
    button
}

fn fill(
    list: &gtk4::Box,
    popover: &gtk4::Popover,
    button: &gtk4::MenuButton,
    disks: &[Disk],
    on_select: std::rc::Rc<dyn Fn(Option<String>)>,
) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
    let heading = gtk4::Label::new(Some(&tr("Disk to Analyze")));
    heading.add_css_class("heading");
    heading.set_xalign(0.0);
    heading.set_margin_start(6);
    heading.set_margin_bottom(4);
    list.append(&heading);

    let current = disk_scope::selected();
    let mut group: Option<gtk4::CheckButton> = None;
    let options = std::iter::once((None, tr("All Disks"), tr("Analyze every disk"))).chain(
        disks.iter().map(|disk| {
            (
                Some(disk.source.clone()),
                disk.mount.display().to_string(),
                tr_args(
                    "{free} free of {total}",
                    &[("{free}", &size(disk.free)), ("{total}", &size(disk.total))],
                ),
            )
        }),
    );
    for (source, title, detail) in options {
        let check = gtk4::CheckButton::new();
        if let Some(group) = &group {
            check.set_group(Some(group));
        } else {
            group = Some(check.clone());
        }
        check.set_active(source == current);
        let texts = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let title = gtk4::Label::new(Some(&title));
        title.set_xalign(0.0);
        let detail = gtk4::Label::new(Some(&detail));
        detail.set_xalign(0.0);
        detail.add_css_class("dim-label");
        detail.add_css_class("caption");
        texts.append(&title);
        texts.append(&detail);
        check.set_child(Some(&texts));
        if let Some(source) = &source {
            check.set_tooltip_text(Some(source));
        }
        let popover = popover.clone();
        let button = button.clone();
        let on_select = on_select.clone();
        let disks = disks.to_vec();
        check.connect_toggled(move |check| {
            if !check.is_active() || source == disk_scope::selected() {
                return;
            }
            popover.popdown();
            let source = source.clone();
            let on_select = on_select.clone();
            let button = button.clone();
            let disks = disks.clone();
            // Se espera a que el menú se cierre antes de lanzar los análisis.
            glib::idle_add_local_once(move || {
                on_select(source);
                update_tooltip(&button, &disks);
            });
        });
        list.append(&check);
    }
}

/// El botón dice qué disco se está analizando.
fn update_tooltip(button: &gtk4::MenuButton, disks: &[Disk]) {
    let selected = disk_scope::selected();
    let text = match disks.iter().find(|d| Some(&d.source) == selected.as_ref()) {
        Some(disk) => tr_args(
            "Analyzing {disk}",
            &[("{disk}", &disk.mount.display().to_string())],
        ),
        None => tr("Analyzing all disks"),
    };
    button.set_tooltip_text(Some(&text));
    if selected.is_some() {
        button.add_css_class("accent");
    } else {
        button.remove_css_class("accent");
    }
}
