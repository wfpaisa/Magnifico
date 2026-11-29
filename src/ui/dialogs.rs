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
