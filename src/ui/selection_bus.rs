//! Lo que cada página de categoría tiene seleccionado actualmente y cuánto lista en
//! total, para que el mapa de esa página muestre la selección frente al conjunto.
use std::{cell::RefCell, rc::Rc};

type Listener = Rc<dyn Fn(usize)>;

struct Bus {
    /// Bytes seleccionados y totales por categoría.
    bytes: [(u64, u64); 10],
    /// Cuál de los dos mapas del desinstalador (aplicaciones 4, restos 5) está en pantalla.
    apps_view: usize,
    listeners: Vec<Listener>,
}

thread_local! {
    static BUS: RefCell<Bus> = RefCell::new(Bus {
        bytes: [(0, 0); 10],
        apps_view: 4,
        listeners: Vec::new(),
    });
}

/// Al reconstruir la ventana, libera los observadores y las selecciones de las páginas anteriores.
pub fn reset() {
    BUS.with(|bus| {
        let mut bus = bus.borrow_mut();
        bus.listeners.clear();
        bus.bytes.fill((0, 0));
        bus.apps_view = 4;
    });
}

/// Publica el estado de selección de una página para compartirlo con los controles de limpieza.
pub fn report(category: usize, selected: u64, total: u64) {
    let listeners = BUS.with(|bus| {
        let mut bus = bus.borrow_mut();
        let Some(slot) = bus.bytes.get_mut(category) else {
            return Vec::new();
        };
        if *slot == (selected, total) {
            return Vec::new();
        }
        *slot = (selected, total);
        bus.listeners.clone()
    });
    for listener in listeners {
        listener(category);
    }
}

/// Consulta la selección compartida para reflejarla en los componentes que la consumen.
pub fn state(category: usize) -> (u64, u64) {
    BUS.with(|bus| bus.borrow().bytes.get(category).copied().unwrap_or((0, 0)))
}

/// Registra un receptor de cambios de selección para mantener sincronizadas las acciones de la
/// interfaz.
pub fn subscribe(listener: impl Fn(usize) + 'static) {
    BUS.with(|bus| bus.borrow_mut().listeners.push(Rc::new(listener)));
}

/// Registra la vista de aplicaciones activa para coordinar su estado con la navegación.
pub fn set_apps_view(category: usize) {
    let listeners = BUS.with(|bus| {
        let mut bus = bus.borrow_mut();
        if bus.apps_view == category {
            return Vec::new();
        }
        bus.apps_view = category;
        bus.listeners.clone()
    });
    for listener in listeners {
        listener(category);
    }
}

/// Consulta la vista de aplicaciones activa para dirigir las acciones al inventario
/// correspondiente.
pub fn apps_view() -> usize {
    BUS.with(|bus| bus.borrow().apps_view)
}
