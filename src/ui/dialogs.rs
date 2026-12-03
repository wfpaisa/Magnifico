//! Utilidades compartidas para ventanas transitorias.
//!
//! `AdwMessageDialog` ajusta su etiqueta de cuerpo a su altura natural completa. Un
//! resumen de limpieza largo (por ejemplo, la salida de `journalctl --vacuum-time`)
//! puede producir, por tanto, un diálogo de miles de píxeles de alto, dejando los
//! botones de respuesta fuera de la pantalla. Estas utilidades mantienen los cuerpos
//! de los diálogos desplazables y acotados por la ventana de la aplicación, y aplican
//! las mismas clases de tema en tiempo de ejecución a cada ventana emergente para que
//! las superficies transitorias coincidan con el panel principal de contenido.

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

/// El alto del cuerpo de un diálogo se limita en función de la ventana padre. La
/// reserva cubre el encabezado, los botones de respuesta y el relleno del diálogo.
const DIALOG_VERTICAL_RESERVE: i32 = 260;
const MIN_BODY_HEIGHT: i32 = 120;
const MAX_BODY_HEIGHT: i32 = 480;
const MIN_BODY_WIDTH: i32 = 360;

/// Ajusta las propiedades compartidas de los diálogos para mantenerlos utilizables junto a la
/// ventana principal.
pub fn prepare_window(window: &impl IsA<gtk4::Window>) {
    let window = window.as_ref();
    window.add_css_class("magnifico-dialog");
    crate::theme::sync_runtime_classes(window);
}

/// Calcula el alto máximo del contenido para que los diálogos quepan en pantallas pequeñas.
pub fn body_max_height(parent: Option<&gtk4::Window>) -> i32 {
    let parent_height = parent
        .map(|window| window.height())
        .filter(|height| *height > 0)
        .unwrap_or(720);

    (parent_height - DIALOG_VERTICAL_RESERVE).clamp(MIN_BODY_HEIGHT, MAX_BODY_HEIGHT)
}

/// Envuelve el contenido en desplazamiento para permitir revisar mensajes más altos que la
/// ventana.
pub fn scrollable_content(
    parent: Option<&gtk4::Window>,
    content: &impl IsA<gtk4::Widget>,
) -> gtk4::ScrolledWindow {
    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .propagate_natural_height(true)
        .max_content_height(body_max_height(parent))
        .min_content_width(MIN_BODY_WIDTH)
        .child(content)
        .build();
    scrolled.add_css_class("dialog-scroll");
    // Mantener la barra de desplazamiento vertical en su propio canal en lugar de
    // desvanecerla como indicador superpuesto, para que un cuerpo de diálogo largo
    // siempre se vea claramente desplazable.
    scrolled.set_overlay_scrolling(false);
    scrolled
}

/// Construye un cuerpo desplazable para presentar texto extenso sin desbordar el diálogo.
pub fn scrollable_body(parent: Option<&gtk4::Window>, text: &str) -> gtk4::ScrolledWindow {
    let label = gtk4::Label::builder()
        .label(text)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .xalign(0.0)
        .halign(gtk4::Align::Fill)
        .selectable(true)
        .build();
    label.add_css_class("dialog-body-text");

    let scrolled = scrollable_content(parent, &label);
    scrolled.set_margin_top(4);
    scrolled.set_margin_bottom(4);
    scrolled
}

/// Crea un diálogo de mensaje con el contenido preparado para comunicar información de forma
/// consistente.
pub fn message_dialog(
    parent: Option<&gtk4::Window>,
    heading: &str,
    body: &str,
) -> adw::MessageDialog {
    let dialog = adw::MessageDialog::new(parent, Some(heading), None);

    if !body.is_empty() {
        dialog.set_extra_child(Some(&scrollable_body(parent, body)));
    }

    prepare_window(&dialog);
    dialog
}

/// Pregunta si lo que no cupo en la papelera porque el disco está lleno se borra sin pasar
/// por ella. Devuelve `true` solo si el usuario lo autoriza.
pub async fn confirm_delete_without_trash(
    widget: &impl IsA<gtk4::Widget>,
    count: usize,
    bytes: Option<u64>,
) -> bool {
    let parent = widget.root().and_downcast::<gtk4::Window>();
    let mut body = crate::i18n::tr_args(
        "{count} items could not be moved to Trash because the disk is full.",
        &[("{count}", &crate::i18n::format_count(count))],
    );
    if let Some(bytes) = bytes {
        body.push(' ');
        body.push_str(&crate::i18n::tr_args(
            "Deleting them without Trash frees {size} right away, but they cannot be restored.",
            &[("{size}", &bytesize::ByteSize(bytes).to_string())],
        ));
    } else {
        body.push(' ');
        body.push_str(&crate::i18n::tr(
            "Deleting them without Trash frees the space right away, but they cannot be restored.",
        ));
    }
    let dialog = message_dialog(
        parent.as_ref(),
        &crate::i18n::tr("Not Enough Space for Trash"),
        &body,
    );
    dialog.add_response("cancel", &crate::i18n::tr("Cancel"));
    dialog.add_response("delete", &crate::i18n::tr("Delete Without Trash"));
    dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let (tx, rx) = async_channel::bounded(1);
    dialog.connect_response(None, move |_, response| {
        let _ = tx.try_send(response == "delete");
    });
    dialog.present();
    rx.recv().await.unwrap_or(false)
}

/// Pide confirmación para una acción destructiva. Los textos ya llegan traducidos.
pub async fn confirm(
    widget: &impl IsA<gtk4::Widget>,
    heading: &str,
    body: &str,
    action: &str,
) -> bool {
    let parent = widget.root().and_downcast::<gtk4::Window>();
    let dialog = message_dialog(parent.as_ref(), heading, body);
    dialog.add_response("cancel", &crate::i18n::tr("Cancel"));
    dialog.add_response("confirm", action);
    dialog.set_response_appearance("confirm", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    let (tx, rx) = async_channel::bounded(1);
    dialog.connect_response(None, move |_, response| {
        let _ = tx.try_send(response == "confirm");
    });
    dialog.present();
    rx.recv().await.unwrap_or(false)
}
