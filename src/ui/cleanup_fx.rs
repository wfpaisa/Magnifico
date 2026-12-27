//! Movimiento de la pantalla de limpieza, dibujado con Cairo sobre el reloj de
//! fotogramas: un indicador que no depende de los iconos animados y las partículas
//! que fluyen del mosaico hacia el botón de limpieza mientras se ejecuta una
//! limpieza.

use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;

pub type Rgb = (f64, f64, f64);

/// Interpola dos valores para calcular estados intermedios de las animaciones.
fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    (
        a.0 + (b.0 - a.0) * t,
        a.1 + (b.1 - a.1) * t,
        a.2 + (b.2 - a.2) * t,
    )
}

/// Suaviza el avance de una transición para evitar cambios bruscos al comenzar o terminar.
fn ease_in_out(t: f64) -> f64 {
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Calcula el tiempo entre fotogramas para mantener estable la velocidad de los efectos.
fn frame_seconds(clock: &gtk4::gdk::FrameClock) -> f64 {
    clock.frame_time() as f64 / 1e6
}

/// Pequeño generador xorshift: a las partículas solo les hace falta parecer dispersas.
struct Rng(u64);

impl Rng {
    /// Inicializa el estado y las dependencias de este componente para gestionar los efectos de
    /// limpieza.
    fn new() -> Self {
        Self(glib::monotonic_time() as u64 | 1)
    }

    /// Avanza el generador de variaciones para distribuir las partículas del efecto.
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Obtiene una variación dentro del intervalo indicado para diversificar las trayectorias
    /// visuales.
    fn range(&mut self, low: f64, high: f64) -> f64 {
        low + (high - low) * self.next()
    }
}

// ───────────────────────────── Spinner ─────────────────────────────

/// Onda de partículas que comparte el color de la sección con el mapa de espacio.
#[derive(Clone)]
pub struct Spinner {
    area: gtk4::DrawingArea,
    spinning: Rc<Cell<bool>>,
    /// Segundos del reloj de fotogramas del último fotograma; la onda se deriva de él.
    phase: Rc<Cell<f64>>,
    tick: Rc<RefCell<Option<gtk4::TickCallbackId>>>,
}

impl Spinner {
    /// Inicializa el estado y las dependencias de este componente para gestionar los efectos de
    /// limpieza.
    pub fn new(size: i32) -> Self {
        let area = gtk4::DrawingArea::new();
        area.add_css_class("pc-particles");
        area.set_content_width(size);
        area.set_content_height(size);
        area.set_halign(gtk4::Align::Center);
        let spinner = Self {
            area,
            spinning: Rc::default(),
            phase: Rc::default(),
            tick: Rc::default(),
        };
        let phase = spinner.phase.clone();
        spinner.area.set_draw_func(move |area, cr, width, height| {
            let color = area.style_context().color();
            draw_spinner(cr, f64::from(width), f64::from(height), phase.get(), &color);
        });
        // Los ticks solo se ejecutan mientras el indicador está en pantalla.
        // Solo entran las celdas compartidas, no el área, para que no haya ciclo.
        let (spinning, phase, slot) = (
            spinner.spinning.clone(),
            spinner.phase.clone(),
            spinner.tick.clone(),
        );
        spinner.area.connect_map(move |area| {
            if spinning.get() {
                start_spin(area, &phase, &slot);
            }
        });
        let slot = spinner.tick.clone();
        spinner.area.connect_unmap(move |_| {
            if let Some(id) = slot.take() {
                id.remove();
            }
        });
        spinner
    }

    /// Construye un indicador de partículas para representar una tarea en curso.
    pub fn spinning_widget(size: i32) -> gtk4::DrawingArea {
        let spinner = Self::new(size);
        spinner.set_spinning(true);
        spinner.area
    }

    /// Devuelve el contenedor visual para integrar este componente en la interfaz.
    pub fn widget(&self) -> &gtk4::DrawingArea {
        &self.area
    }

    /// Consulta si el indicador sigue activo para coordinar su animación.
    pub fn is_spinning(&self) -> bool {
        self.spinning.get()
    }

    /// Activa o detiene el indicador para reflejar el estado de la operación.
    pub fn set_spinning(&self, on: bool) {
        self.spinning.set(on);
        self.area.set_visible(on);
        if !on {
            if let Some(id) = self.tick.take() {
                id.remove();
            }
        } else if self.area.is_mapped() {
            self.start_ticks();
        }
    }

    /// Registra las actualizaciones por fotograma para avanzar el indicador mientras sea
    /// necesario.
    fn start_ticks(&self) {
        start_spin(&self.area, &self.phase, &self.tick);
    }
}

/// Limita el repintado del indicador y respeta la preferencia de movimiento del sistema.
fn start_spin(
    area: &gtk4::DrawingArea,
    phase: &Rc<Cell<f64>>,
    slot: &Rc<RefCell<Option<gtk4::TickCallbackId>>>,
) {
    if slot.borrow().is_some() || !adw::is_animations_enabled(area) {
        return;
    }
    let phase = phase.clone();
    let id = area.add_tick_callback(move |area, clock| {
        let now = frame_seconds(clock);
        if now - phase.get() >= 1.0 / 30.0 - 0.001 {
            phase.set(now);
            area.queue_draw();
        }
        glib::ControlFlow::Continue
    });
    slot.replace(Some(id));
}

/// Un frente luminoso cruza la franja. La variación por celda es estable entre
/// fotogramas para que las partículas se agrupen sin parpadear.
fn wave(seconds: f64, x: f64, y: f64) -> f64 {
    let phase = seconds / 1.8 - 0.75 * x - 0.12 * y;
    (0.5 + 0.5 * (phase * 2.0 * PI).cos()).powi(3)
}

/// El indicador central usa una franja del mapa. Los espacios pequeños usan
/// una matriz compacta para conservar el contorno de cada cuadrado.
fn draw_spinner(
    cr: &gtk4::cairo::Context,
    width: f64,
    height: f64,
    seconds: f64,
    color: &gtk4::gdk::RGBA,
) {
    let wide = width >= 2.0 * height;
    let (cols, rows) = if wide {
        (18, 5)
    } else if width < 24.0 {
        (3, 3)
    } else {
        (5, 5)
    };
    let pitch = (width / cols as f64)
        .min(height / rows as f64)
        .floor()
        .max(1.0);
    let left = (width - pitch * cols as f64) * 0.5;
    let top = (height - pitch * rows as f64) * 0.5;
    let rgb = (
        color.red() as f64,
        color.green() as f64,
        color.blue() as f64,
    );
    for col in 0..cols {
        for row in 0..rows {
            let index = col * rows + row;
            let jitter = ((index * 37 + col * 11) % 23) as f64 / 22.0 - 0.5;
            let pulse = wave(
                seconds,
                col as f64 / cols as f64,
                row as f64 / rows as f64 + jitter * 0.4,
            );
            let spread = if wide {
                (1.0 - pulse) * jitter * pitch * 1.5
            } else {
                0.0
            };
            let side = (pitch - 1.0) * (0.72 + 0.28 * pulse);
            let x = left + (col as f64 + 0.5) * pitch - side * 0.5;
            let y = top + (row as f64 + 0.5) * pitch - side * 0.5 + spread;
            let (r, g, b) = mix(rgb, (1.0, 1.0, 1.0), 0.23 * pulse);
            cr.set_source_rgba(r, g, b, 0.30 + 0.70 * pulse);
            cr.rectangle(x, y, side, side);
            let _ = cr.fill();
        }
    }
}

#[cfg(test)]
mod loader_tests {
    use super::wave;

    #[test]
    fn wave_crosses_the_grid_and_repeats_without_a_jump() {
        for i in 0..18 {
            let x = i as f64 / 18.0;
            let peak = x * 0.75 * 1.8;
            assert!((wave(peak, x, 0.0) - 1.0).abs() < 1e-9);
            assert!(wave(peak + 0.9, x, 0.0) < 1e-9);
            assert!((wave(0.0, x, 0.3) - wave(1.8, x, 0.3)).abs() < 1e-9);
        }
    }
}

// ──────────────────────────── Particles ────────────────────────────

/// La parte de las partículas correspondiente a un mosaico.
pub struct Burst {
    /// Límites del mosaico en las coordenadas de la capa de partículas.
    pub rect: (f64, f64, f64, f64),
    pub rgb: Rgb,
    /// Proporción de todo lo que se limpia, 0–1: los mosaicos más grandes sueltan más.
    pub weight: f64,
}

struct Particle {
    from: (f64, f64),
    via: (f64, f64),
    to: (f64, f64),
    /// Cuándo abandona su mosaico, en segundos desde que comenzó el flujo.
    delay: f64,
    duration: f64,
    size: f64,
    spin: f64,
    rgb: Rgb,
}

/// Partículas por segundo de todo el flujo.
const STREAM_RATE: f64 = 70.0;

struct Flock {
    particles: Vec<Particle>,
    emitters: Vec<Burst>,
    /// Mientras esté activado, nuevas partículas siguen saliendo de los mosaicos.
    streaming: bool,
    /// Partículas fraccionarias pendientes para el siguiente fotograma.
    owed: f64,
    started: Option<f64>,
    now: f64,
    /// Dónde aterrizan las partículas; allí ondulan los anillos de choque.
    target: (f64, f64),
    /// Cuándo aterriza la primera partícula, para que los anillos empiecen con ella.
    first_landing: f64,
    rng: Rng,
}

impl Default for Flock {
    /// Construye los valores iniciales de este tipo para disponer de una configuración de
    /// referencia en los efectos de limpieza.
    fn default() -> Self {
        Self {
            particles: Vec::new(),
            emitters: Vec::new(),
            streaming: false,
            owed: 0.0,
            started: None,
            now: 0.0,
            target: (0.0, 0.0),
            first_landing: f64::MAX,
            rng: Rng::new(),
        }
    }
}

impl Flock {
    /// Crea partículas del efecto para representar la limpieza de elementos.
    fn spawn(&mut self, burst_index: usize) {
        let burst = &self.emitters[burst_index];
        let (x, y, w, h) = burst.rect;
        let rgb = burst.rgb;
        let rng = &mut self.rng;
        let from = (
            rng.range(x + 6.0, x + (w - 6.0).max(7.0)),
            rng.range(y + 6.0, y + (h - 6.0).max(7.0)),
        );
        let to = (
            self.target.0 + rng.range(-5.0, 5.0),
            self.target.1 + rng.range(-3.0, 3.0),
        );
        let via = (
            (from.0 + to.0) / 2.0 + rng.range(-60.0, 60.0),
            from.1.min(to.1) - rng.range(60.0, 160.0),
        );
        let particle = Particle {
            from,
            via,
            to,
            delay: self.now,
            duration: rng.range(0.38, 0.58),
            size: rng.range(2.5, 6.0),
            spin: rng.range(-6.0, 6.0),
            rgb: mix(rgb, (1.0, 1.0, 1.0), rng.range(0.0, 0.35)),
        };
        self.first_landing = self.first_landing.min(particle.delay + particle.duration);
        self.particles.push(particle);
    }

    /// Avanza posiciones y estados de partículas para actualizar el efecto en cada fotograma.
    fn step(&mut self, elapsed: f64) {
        if self.streaming && !self.emitters.is_empty() {
            self.owed += STREAM_RATE * elapsed.min(0.1);
            let total: f64 = self.emitters.iter().map(|b| b.weight.max(0.05)).sum();
            while self.owed >= 1.0 {
                self.owed -= 1.0;
                let mut pick = self.rng.range(0.0, total);
                let mut index = 0;
                for (i, burst) in self.emitters.iter().enumerate() {
                    index = i;
                    pick -= burst.weight.max(0.05);
                    if pick <= 0.0 {
                        break;
                    }
                }
                self.spawn(index);
            }
        }
        let now = self.now;
        self.particles.retain(|p| now < p.delay + p.duration);
    }
}

/// Una capa transparente colocada sobre la tarjeta de limpieza.
#[derive(Clone)]
pub struct Particles {
    area: gtk4::DrawingArea,
    flock: Rc<RefCell<Flock>>,
    tick: Rc<RefCell<Option<gtk4::TickCallbackId>>>,
}

impl Particles {
    /// Inicializa el estado y las dependencias de este componente para gestionar los efectos de
    /// limpieza.
    pub fn new() -> Self {
        let area = gtk4::DrawingArea::new();
        area.set_can_target(false);
        area.set_hexpand(true);
        area.set_vexpand(true);
        let flock: Rc<RefCell<Flock>> = Rc::default();
        let drawn = flock.clone();
        area.set_draw_func(move |_, cr, _, _| {
            draw_flock(&drawn.borrow(), cr);
        });
        Self {
            area,
            flock,
            tick: Rc::default(),
        }
    }

    /// Devuelve el contenedor visual para integrar este componente en la interfaz.
    pub fn widget(&self) -> &gtk4::DrawingArea {
        &self.area
    }

    /// Inicia una emisión continuada de partículas para acompañar la limpieza en curso.
    pub fn stream(&self, bursts: Vec<Burst>, target: (f64, f64)) {
        if bursts.is_empty() || !adw::is_animations_enabled(&self.area) {
            return;
        }
        {
            let mut flock = self.flock.borrow_mut();
            flock.emitters = bursts;
            flock.target = target;
            flock.streaming = true;
            if self.tick.borrow().is_none() {
                flock.particles.clear();
                flock.started = None;
                flock.now = 0.0;
                flock.first_landing = f64::MAX;
            }
            // Emite al iniciar para que incluso las limpiezas breves tengan respuesta.
            flock.owed = 3.0;
            flock.step(0.0);
        }
        if self.tick.borrow().is_some() {
            return;
        }
        let flock = self.flock.clone();
        let slot = self.tick.clone();
        let id = self.area.add_tick_callback(move |area, clock| {
            let now = frame_seconds(clock);
            let finished = {
                let mut flock = flock.borrow_mut();
                let started = *flock.started.get_or_insert(now);
                let before = flock.now;
                flock.now = now - started;
                let elapsed = flock.now - before;
                flock.step(elapsed);
                !flock.streaming && flock.particles.is_empty()
            };
            area.queue_draw();
            if finished {
                slot.replace(None);
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        self.tick.replace(Some(id));
    }

    /// Detiene la emisión de nuevas partículas para finalizar el efecto de una operación.
    pub fn stop_stream(&self) {
        let mut flock = self.flock.borrow_mut();
        flock.streaming = false;
        flock.emitters.clear();
    }
}

/// Evalúa una curva de Bézier para calcular trayectorias suaves hacia el destino.
fn bezier(a: (f64, f64), b: (f64, f64), c: (f64, f64), t: f64) -> (f64, f64) {
    let u = 1.0 - t;
    (
        u * u * a.0 + 2.0 * u * t * b.0 + t * t * c.0,
        u * u * a.1 + 2.0 * u * t * b.1 + t * t * c.1,
    )
}

/// Azul eléctrico al que se transforman las partículas al acercarse al rayo.
const SPARK: Rgb = (0.36, 0.72, 1.0);

/// Dibuja las partículas activas para representar el flujo de elementos limpiados.
fn draw_flock(flock: &Flock, cr: &gtk4::cairo::Context) {
    if flock.particles.is_empty() && !flock.streaming {
        return;
    }
    let now = flock.now;
    cr.set_line_cap(gtk4::cairo::LineCap::Round);
    for p in &flock.particles {
        if now < p.delay {
            continue;
        }
        let t = ((now - p.delay) / p.duration).clamp(0.0, 1.0);
        if t >= 1.0 {
            continue;
        }
        let e = ease_in_out(t);
        let (x, y) = bezier(p.from, p.via, p.to, e);
        let size = p.size * (1.0 - 0.55 * e);
        let alpha = 1.0 - ((t - 0.88) / 0.12).max(0.0);
        // El color del grupo se carga en azul eléctrico durante el trayecto.
        let rgb = mix(p.rgb, SPARK, (e * 1.2).min(1.0).powi(2));
        // Una ligera estela detrás que crece a medida que acelera.
        let (tx, ty) = bezier(p.from, p.via, p.to, ease_in_out((t - 0.07).max(0.0)));
        cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.35 * alpha);
        cr.set_line_width(size * 0.9);
        cr.move_to(tx, ty);
        cr.line_to(x, y);
        let _ = cr.stroke();
        // Un brillo suave y, después, el bit en sí como un pequeño cuadrado rotado.
        cr.set_source_rgba(rgb.0, rgb.1, rgb.2, 0.22 * alpha);
        cr.arc(x, y, size * 2.0, 0.0, 2.0 * PI);
        let _ = cr.fill();
        cr.save().ok();
        cr.translate(x, y);
        cr.rotate(p.spin * t);
        let core = mix(rgb, (1.0, 1.0, 1.0), e * 0.5);
        cr.set_source_rgba(core.0, core.1, core.2, alpha);
        cr.rectangle(-size / 2.0, -size / 2.0, size, size);
        let _ = cr.fill();
        cr.restore().ok();
    }
    // Anillos de choque que emergen del rayo mientras llega la energía.
    // Mientras el flujo sigue activo no dejan de llegar, una onda tras otra.
    let mut since = now - flock.first_landing;
    if flock.streaming && since > 0.0 {
        since %= 0.84;
    }
    if since > 0.0 {
        let (cx, cy) = flock.target;
        for k in 0..3 {
            let local = since - f64::from(k) * 0.28;
            if !(0.0..0.7).contains(&local) {
                continue;
            }
            let t = local / 0.7;
            cr.set_source_rgba(SPARK.0, SPARK.1, SPARK.2, 0.55 * (1.0 - t));
            cr.set_line_width(3.0 * (1.0 - t) + 0.5);
            cr.arc(cx, cy, 30.0 + 46.0 * ease_in_out(t), 0.0, 2.0 * PI);
            let _ = cr.stroke();
        }
    }
}

/// Construye el icono de actividad para identificar visualmente la acción de limpieza.
pub fn bolt_icon(size: i32) -> gtk4::DrawingArea {
    let bolt = gtk4::DrawingArea::new();
    bolt.set_content_width(size);
    bolt.set_content_height(size);
    bolt.set_valign(gtk4::Align::Center);
    bolt.set_draw_func(move |_, cr, width, height| {
        draw_bolt(
            cr,
            f64::from(width) / 2.0,
            f64::from(height) / 2.0,
            f64::from(size),
            0.0,
        );
    });
    bolt
}

/// Traza el símbolo de actividad para integrarlo en los controles dibujados.
pub fn draw_bolt(cr: &gtk4::cairo::Context, cx: f64, cy: f64, size: f64, glow: f64) {
    let path = |cr: &gtk4::cairo::Context| {
        cr.move_to(5.22576, 11.3294);
        cr.line_to(12.224, 2.34651);
        cr.curve_to(12.7713, 1.64397, 13.7972, 2.08124, 13.7972, 3.01707);
        cr.line_to(13.7972, 9.96994);
        cr.curve_to(13.7972, 10.5305, 14.1995, 10.985, 14.6958, 10.985);
        cr.line_to(18.0996, 10.985);
        cr.curve_to(18.8729, 10.985, 19.2851, 12.0149, 18.7742, 12.6706);
        cr.line_to(11.776, 21.6535);
        cr.curve_to(11.2287, 22.356, 10.2028, 21.9188, 10.2028, 20.9829);
        cr.line_to(10.2028, 14.0301);
        cr.curve_to(10.2028, 13.4695, 9.80048, 13.015, 9.3042, 13.015);
        cr.line_to(5.90035, 13.015);
        cr.curve_to(5.12711, 13.015, 4.71494, 11.9851, 5.22576, 11.3294);
        cr.close_path();
    };
    if glow > 0.0 {
        let halo = gtk4::cairo::RadialGradient::new(cx, cy, 0.0, cx, cy, size * 0.75);
        halo.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, 0.75 * glow);
        halo.add_color_stop_rgba(1.0, 0.75, 0.88, 1.0, 0.0);
        let _ = cr.set_source(&halo);
        cr.arc(cx, cy, size * 0.75, 0.0, 2.0 * PI);
        let _ = cr.fill();
    }
    cr.save().ok();
    cr.translate(cx - size / 2.0, cy - size / 2.0);
    cr.scale(size / 24.0, size / 24.0);
    cr.set_line_join(gtk4::cairo::LineJoin::Round);
    // Sombra proyectada en el azul profundo del icono.
    cr.save().ok();
    cr.translate(0.0, 0.9);
    path(cr);
    cr.set_source_rgba(0.0, 0.227, 0.549, 0.45);
    let _ = cr.fill();
    cr.restore().ok();
    path(cr);
    let fill = gtk4::cairo::LinearGradient::new(7.0, 2.0, 17.0, 22.0);
    fill.add_color_stop_rgb(0.0, 1.0, 1.0, 1.0);
    fill.add_color_stop_rgb(0.6, 0.918, 0.961, 1.0);
    fill.add_color_stop_rgb(1.0, 0.725, 0.863, 1.0);
    let _ = cr.set_source(&fill);
    let _ = cr.fill_preserve();
    cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
    cr.set_line_width(0.35);
    let _ = cr.stroke();
    cr.restore().ok();
}
