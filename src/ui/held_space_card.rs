//! Aviso de espacio retenido: archivos borrados que un programa sigue teniendo abiertos. Se
//! muestra sobre el Analizador porque ese espacio no aparece en ninguna carpeta.

use super::dialogs;
use super::review_widgets::{home_path, size};
use crate::i18n::{tr, tr_args};
use crate::services::held_space::{self, HeldFile};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita::prelude::*;
use std::time::Duration;

/// Cuántos archivos retenidos se muestran como máximo.
const MAX_CARDS: usize = 3;

/// Crea el contenedor vacío donde aparecen los avisos.
pub fn area() -> gtk4::Box {
    let area = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    area.set_visible(false);
    area
}

/// Busca de nuevo el espacio retenido y redibuja los avisos.
pub fn refresh(area: &gtk4::Box) {
    let (tx, rx) = async_channel::bounded(1);
    crate::runtime().spawn_blocking(move || {
        let _ = tx.send_blocking(held_space::held_files(held_space::MIN_HELD_SIZE));
    });
    let area = area.clone();
    glib::spawn_future_local(async move {
        if let Ok(files) = rx.recv().await {
            show(&area, files);
        }
    });
}

fn show(area: &gtk4::Box, files: Vec<HeldFile>) {
    while let Some(child) = area.first_child() {
        area.remove(&child);
    }
    area.set_visible(!files.is_empty());
    for file in files.into_iter().take(MAX_CARDS) {
        area.append(&card(area, file));
    }
}

fn programs(file: &HeldFile) -> String {
    if file.programs.is_empty() {
        tr("A program")
    } else {
        file.programs.join(", ")
    }
}

fn card(area: &gtk4::Box, file: HeldFile) -> gtk4::Widget {
    let card = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    card.add_css_class("held-space-card");

    let icon = gtk4::Image::from_icon_name("pc-dialog-warning-symbolic");
    icon.add_css_class("warning");
    icon.set_valign(gtk4::Align::Center);
    card.append(&icon);

    let texts = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    texts.set_hexpand(true);
    let title = gtk4::Label::new(Some(&tr_args(
        "{program} is holding {size} in a deleted file",
        &[
            ("{program}", &programs(&file)),
            ("{size}", &size(file.size)),
        ],
    )));
    title.add_css_class("heading");
    title.set_xalign(0.0);
    title.set_wrap(true);
    let detail = gtk4::Label::new(Some(&tr(
        "The file no longer appears in any folder, but the space is not freed while the program keeps it open.",
    )));
    detail.add_css_class("dim-label");
    detail.set_xalign(0.0);
    detail.set_wrap(true);
    let path = gtk4::Label::new(Some(&home_path(&file.path)));
    path.add_css_class("dim-label");
    path.add_css_class("caption");
    path.set_xalign(0.0);
    path.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    path.set_tooltip_text(Some(&file.path.display().to_string()));
    texts.append(&title);
    texts.append(&detail);
    texts.append(&path);
    card.append(&texts);

    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    buttons.set_valign(gtk4::Align::Center);
    let empty = gtk4::Button::with_label(&tr("Empty File"));
    empty.add_css_class("pc-secondary-button");
    let close = gtk4::Button::with_label(&tr("Close Program"));
    close.add_css_class("pc-secondary-button");
    buttons.append(&empty);
    buttons.append(&close);
    card.append(&buttons);

    let empty_file = file.clone();
    let empty_area = area.clone();
    empty.connect_clicked(move |button| {
        let file = empty_file.clone();
        let area = empty_area.clone();
        let button = button.clone();
        glib::spawn_future_local(async move {
            let program = programs(&file);
            let body = tr_args(
                "Emptying it frees {size} right away. {program} keeps it open, so if it keeps writing, the file grows again.",
                &[("{size}", &size(file.size)), ("{program}", &program)],
            );
            if !dialogs::confirm(&button, &tr("Empty Deleted File?"), &body, &tr("Empty File"))
                .await
            {
                return;
            }
            let freed = file.size;
            let result = run(move || held_space::empty(&file)).await;
            match result {
                Ok(()) => super::review_widgets::report(
                    &button,
                    &tr_args(
                        "Freed {size} from a deleted file held by {program}.",
                        &[("{size}", &size(freed)), ("{program}", &program)],
                    ),
                ),
                Err(error) => show_error(&button, &error),
            }
            refresh(&area);
        });
    });

    let close_area = area.clone();
    close.connect_clicked(move |button| {
        let file = file.clone();
        let area = close_area.clone();
        let button = button.clone();
        glib::spawn_future_local(async move {
            let program = programs(&file);
            let body = tr_args(
                "{program} will be asked to close, as if you closed its window. Unsaved work in it may be lost. The {size} are freed when it closes.",
                &[("{size}", &size(file.size)), ("{program}", &program)],
            );
            let heading = tr_args("Close {program}?", &[("{program}", &program)]);
            if !dialogs::confirm(&button, &heading, &body, &tr("Close Program")).await {
                return;
            }
            if let Err(error) = run(move || held_space::close_programs(&file)).await {
                show_error(&button, &error);
            }
            // El programa tarda un momento en cerrarse y soltar el archivo.
            glib::timeout_future(Duration::from_millis(1500)).await;
            refresh(&area);
        });
    });

    card.upcast()
}

async fn run(job: impl FnOnce() -> std::io::Result<()> + Send + 'static) -> std::io::Result<()> {
    let (tx, rx) = async_channel::bounded(1);
    crate::runtime().spawn_blocking(move || {
        let _ = tx.send_blocking(job());
    });
    rx.recv()
        .await
        .unwrap_or_else(|_| Err(std::io::Error::other("cancelled")))
}

fn show_error(widget: &impl IsA<gtk4::Widget>, error: &std::io::Error) {
    let parent = widget.root().and_downcast::<gtk4::Window>();
    let dialog = dialogs::message_dialog(
        parent.as_ref(),
        &tr("Could Not Free the Space"),
        &error.to_string(),
    );
    dialog.add_response("ok", "OK");
    dialog.set_default_response(Some("ok"));
    dialog.present();
}
