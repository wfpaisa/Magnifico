//! Capa transparente para el vuelo en arco desde el mapa hasta la papelera.
//! El reloj de la interfaz avanza independientemente del trabajo de borrado.
use gtk4::{glib, prelude::*};
use std::{cell::RefCell, rc::Rc};

/// Obtiene el tiempo de animación para calcular el desplazamiento de las partículas de
/// limpieza.
fn now() -> f64 {
    glib::monotonic_time() as f64 / 1e6
}

struct Flight {
    from: (f64, f64),
    to: (f64, f64),
    start: f64,
    duration: f64,
    size: f64,
    token: &'static str,
    target: glib::WeakRef<gtk4::Widget>,
}

#[derive(Default)]
struct State {
    flights: Vec<Flight>,
    hit: Option<glib::SourceId>,
    tick: Option<gtk4::TickCallbackId>,
}

#[derive(Clone)]
pub struct FlightLayer {
    area: gtk4::DrawingArea,
    state: Rc<RefCell<State>>,
}

impl FlightLayer {
    /// Inicializa el estado y las dependencias de este componente para gestionar las
    /// animaciones hacia la papelera.
    pub fn new() -> Self {
        let area = gtk4::DrawingArea::new();
        area.set_can_target(false);
        area.set_hexpand(true);
        area.set_vexpand(true);
        let state: Rc<RefCell<State>> = Rc::default();
        let drawn = state.clone();
        area.set_draw_func(move |area, cr, _, _| {
            let t = now();
            // Resuelve cada color una vez por fotograma para respetar cambios de tema.
            let mut colors = std::collections::HashMap::new();
            for f in &drawn.borrow().flights {
                if t < f.start {
                    continue;
                }
                let p = ((t - f.start) / f.duration).clamp(0.0, 1.0);
                if p >= 1.0 {
                    continue;
                }
                // Acelera hacia la papelera y se reduce por el camino.
                let e = p * (0.5 + 0.5 * p);
                let x = f.from.0 + (f.to.0 - f.from.0) * e;
                let arc = |t: f64| 4.0 * t * (1.0 - t) * 48.0_f64.min(f.from.1 * 0.3);
                let y = f.from.1 + (f.to.1 - f.from.1) * e - arc(e);
                let c = colors
                    .entry(f.token)
                    .or_insert_with(|| super::overview_grid::lookup(area, f.token));
                let size = (f.size + 2.0) * (1.0 - 0.6 * e);
                let alpha = 1.0 - ((p - 0.85) / 0.15).max(0.0);
                // Breve estela detrás de la celda y, después, la propia celda.
                let back = (p - 0.10).max(0.0);
                let back = back * (0.5 + 0.5 * back);
                cr.set_source_rgba(
                    f64::from(c.red()),
                    f64::from(c.green()),
                    f64::from(c.blue()),
                    0.3 * alpha,
                );
                cr.set_line_width(size * 0.8);
                cr.move_to(
                    f.from.0 + (f.to.0 - f.from.0) * back,
                    f.from.1 + (f.to.1 - f.from.1) * back - arc(back),
                );
                cr.line_to(x, y);
                let _ = cr.stroke();
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.35 * alpha);
                cr.rectangle(
                    x - size / 2.0 - 1.0,
                    y - size / 2.0 - 1.0,
                    size + 2.0,
                    size + 2.0,
                );
                let _ = cr.fill();
                cr.set_source_rgba(
                    f64::from(c.red()),
                    f64::from(c.green()),
                    f64::from(c.blue()),
                    alpha,
                );
                cr.rectangle(x - size / 2.0, y - size / 2.0, size, size);
                let _ = cr.fill();
            }
        });
        Self { area, state }
    }

    /// Devuelve el contenedor visual para integrar este componente en la interfaz.
    pub fn widget(&self) -> &gtk4::DrawingArea {
        &self.area
    }

    /// Convierte el destino a coordenadas de la capa para dirigir los elementos hacia la
    /// papelera.
    pub fn target_point(&self, widget: &gtk4::Widget) -> (f64, f64) {
        let centre =
            gtk4::graphene::Point::new(widget.width() as f32 / 2.0, widget.height() as f32 / 2.0);
        widget
            .compute_point(&self.area, &centre)
            .map_or((0.0, 0.0), |p| (f64::from(p.x()), f64::from(p.y())))
    }

    /// Inicia el vuelo de los elementos limpiados para representar visualmente su retirada.
    pub fn launch(
        &self,
        origin: (f64, f64, f64),
        to: (f64, f64),
        token: &'static str,
        start: f64,
        duration: f64,
        target: &gtk4::Widget,
    ) {
        self.state.borrow_mut().flights.push(Flight {
            from: (origin.0, origin.1),
            to,
            start,
            duration,
            size: origin.2,
            token,
            target: target.downgrade(),
        });
        self.ensure_tick();
    }

    /// Activa el reloj mientras hay vuelos pendientes para avanzar la animación sin mantener
    /// trabajo innecesario.
    fn ensure_tick(&self) {
        if self.state.borrow().tick.is_some() {
            return;
        }
        let state = self.state.clone();
        let id = self.area.add_tick_callback(move |area, _| {
            let t = now();
            let mut hit = None;
            let busy = {
                let mut state = state.borrow_mut();
                state.flights.retain(|f| {
                    if t < f.start + f.duration {
                        return true;
                    }
                    if hit.is_none() {
                        hit = f.target.upgrade();
                    }
                    false
                });
                !state.flights.is_empty()
            };
            // Todos los vuelos comparten la papelera. Prolonga un único destello.
            if let Some(widget) = hit {
                if let Some(timer) = state.borrow_mut().hit.take() {
                    timer.remove();
                }
                widget.add_css_class("pc-trash-hit");
                let pending = state.clone();
                state.borrow_mut().hit = Some(glib::timeout_add_local_once(
                    std::time::Duration::from_millis(260),
                    move || {
                        pending.borrow_mut().hit = None;
                        widget.remove_css_class("pc-trash-hit");
                    },
                ));
            }
            area.queue_draw();
            if busy {
                glib::ControlFlow::Continue
            } else {
                state.borrow_mut().tick = None;
                glib::ControlFlow::Break
            }
        });
        self.state.borrow_mut().tick = Some(id);
    }
}
