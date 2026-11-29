//! Cursor de mano ("pointer") sobre todo lo que el usuario pueda pulsar.
//!
//! GTK 4 no tiene la propiedad CSS `cursor`, y la aplicación construye la
//! mayoría de sus botones y filas al vuelo, así que en lugar de etiquetar
//! cada widget observamos el puntero a nivel de ventana: la primera vez que
//! se posa sobre un widget accionable, ese widget recibe el cursor de
//! pointer y lo conserva a partir de entonces.
//!
//! Los widgets con un `GestureClick` propio (mapas de árbol, filas que se
//! marcan al pulsar en cualquier parte) ajustan su cursor donde se añade el
//! gesto; los contenedores GTK también llevan gestos de pulsación internos,
//! así que los gestos por sí solos no son una señal fiable aquí.

use glib::translate::ToGlibPtr;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::ActionRowExt;

/// Instala el comportamiento de cursor de la interfaz para señalar controles accionables.
pub fn install(window: &impl IsA<gtk4::Widget>) {
    let motion = gtk4::EventControllerMotion::new();
    motion.set_propagation_phase(gtk4::PropagationPhase::Capture);
    motion.connect_motion(|controller, x, y| {
        let Some(root) = controller.widget() else {
            return;
        };
        if let Some(target) = root.pick(x, y, gtk4::PickFlags::DEFAULT) {
            mark_clickable(&target);
        }
    });
    window.add_controller(motion);
}

/// Sube desde el objetivo y asigna el cursor de enlace al primer ancestro accionable; se
/// detiene ante un cursor ya definido para respetar campos de texto y controles personalizados.
fn mark_clickable(target: &gtk4::Widget) {
    let mut current = Some(target.clone());
    while let Some(widget) = current {
        if widget.cursor().is_some() {
            return;
        }
        if is_clickable(&widget) {
            widget.set_cursor_from_name(Some("pointer"));
            return;
        }
        current = widget.parent();
    }
}

/// Comprueba si el control puede recibir una acción para decidir su cursor.
fn is_clickable(widget: &gtk4::Widget) -> bool {
    if !widget.is_sensitive() {
        return false;
    }
    if widget.is::<gtk4::Button>()
        || widget.is::<gtk4::Switch>()
        || widget.is::<gtk4::CheckButton>()
        || widget.is::<gtk4::DropDown>()
    {
        return true;
    }
    // Elementos de menú dentro de menús emergentes.
    if widget.css_name() == "modelbutton" {
        return true;
    }
    if let Some(row) = widget.downcast_ref::<gtk4::ListBoxRow>() {
        return row_does_something(row);
    }
    false
}

/// Detecta si una fila tiene acciones para no sugerir interactividad donde no existe.
fn row_does_something(row: &gtk4::ListBoxRow) -> bool {
    if !row.is_activatable() {
        return false;
    }
    if row.is::<adw::ComboRow>() {
        return true;
    }
    if let Some(action_row) = row.downcast_ref::<adw::ActionRow>() {
        if action_row.activatable_widget().is_some() || has_handler(action_row, "activated") {
            return true;
        }
        // La fila de cabecera que expande o contrae un AdwExpanderRow.
        if row.ancestor(adw::ExpanderRow::static_type()).is_some() && row.has_css_class("header") {
            return true;
        }
    }
    row.parent()
        .and_downcast::<gtk4::ListBox>()
        .is_some_and(|list| has_handler(&list, "row-activated"))
}

/// Comprueba si hay un manejador conectado para reconocer controles con respuesta a
/// pulsaciones.
fn has_handler(object: &impl IsA<glib::Object>, signal: &str) -> bool {
    let Some(id) = glib::subclass::SignalId::lookup(signal, object.type_()) else {
        return false;
    };
    let obj: &glib::Object = object.upcast_ref();
    // SAFETY: puntero de objeto válido e identificador de señal buscado en su tipo.
    unsafe {
        glib::gobject_ffi::g_signal_has_handler_pending(
            obj.to_glib_none().0,
            glib::translate::IntoGlib::into_glib(id),
            0,
            glib::ffi::GFALSE,
        ) != glib::ffi::GFALSE
    }
}
