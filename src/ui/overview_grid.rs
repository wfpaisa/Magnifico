//! Vista general del disco como una cuadrícula de 100 × 11 celdas
//! cuadradas, un color por categoría, ordenadas por peso con el espacio
//! libre al final.
//!
//! La cuadrícula conserva su propio estado entre renderizados, de modo que la
//! página puede entregarle una nueva distribución en cualquier momento y esta
//! anima la diferencia: las celdas que cambian de dueño destellan en blanco y
//! adoptan el nuevo color en orden aleatorio («píxeles»), y tras una limpieza
//! las celdas eliminadas vuelan en arco hacia el botón de la papelera,
//! primero las más cercanas, dejando un hueco hasta que aterrizan.
use gtk4::{glib, prelude::*};
use std::{cell::RefCell, rc::Rc};

pub const COLS: usize = 100;
pub const ROWS: usize = 11;
/// Las páginas de categoría llevan una copia más achatada del mapa.
pub const STRIP_ROWS: usize = 6;
/// Id de segmento para el espacio cuyo dueño aún se está midiendo: sus celdas parpadean.
pub const PENDING: usize = usize::MAX;
const GAP: f64 = 1.0;
const CORNER: f64 = 4.0;
/// Segundos que una celda tarda en pasar del destello blanco a su color.
const FLASH: f64 = 0.18;
/// Ventana en la que las celdas de un cambio eligen su momento aleatorio.
const SCATTER: f64 = 0.22;
const STAGGER: f64 = 0.38;
const FLIGHT: f64 = 0.82;
/// Eliminaciones permanentes: cada celda se encoge durante este tiempo, en un momento aleatorio.
const DISSOLVE: f64 = 0.68;

/// Pequeño generador xorshift: a las celdas solo les hace falta parecer dispersas.
struct Rng(u64);
impl Rng {
    /// Define el rango de una propiedad numérica para controlar sus valores durante las
    /// animaciones.
    fn double_range(&mut self, low: f64, high: f64) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        low + (self.0 % 10_000) as f64 / 10_000.0 * (high - low)
    }
}

/// Obtiene el tiempo de animación para calcular transiciones independientes de la frecuencia de
/// dibujado.
fn now() -> f64 {
    glib::monotonic_time() as f64 / 1e6
}

/// Reparte las celdas por restos mayores, llena el total y conserva al menos una por segmento
/// no vacío para no ocultar categorías pequeñas.
pub fn allocate(fractions: &[f64], cells: usize) -> Vec<usize> {
    let total: f64 = fractions.iter().map(|f| f.max(0.0)).sum();
    if total <= 0.0 {
        return vec![0; fractions.len()];
    }
    let exact: Vec<f64> = fractions
        .iter()
        .map(|f| f.max(0.0) / total * cells as f64)
        .collect();
    let mut counts: Vec<usize> = exact.iter().map(|v| v.floor() as usize).collect();
    let missing = cells - counts.iter().sum::<usize>();
    let mut order: Vec<usize> = (0..exact.len()).collect();
    order.sort_by(|&a, &b| {
        (exact[b] - exact[b].floor())
            .partial_cmp(&(exact[a] - exact[a].floor()))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for &i in order.iter().cycle().take(missing) {
        counts[i] += 1;
    }
    for i in 0..counts.len() {
        if counts[i] == 0 && exact[i] > 0.0 {
            if let Some(big) = (0..counts.len()).max_by_key(|&j| counts[j]) {
                if counts[big] > 1 {
                    counts[big] -= 1;
                    counts[i] = 1;
                }
            }
        }
    }
    counts
}

/// Ordena las celdas de los segmentos para construir una distribución visual estable.
pub fn layout(fractions: &[f64], cells: usize) -> Vec<usize> {
    let mut owner = Vec::with_capacity(cells);
    for (segment, count) in allocate(fractions, cells).into_iter().enumerate() {
        owner.extend(std::iter::repeat_n(segment, count));
    }
    owner
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Phase {
    Settled,
    /// Pasa a `to` en `at`, con un destello blanco.
    Change {
        at: f64,
        to: usize,
    },
    /// Al aterrizar adopta el destino de la lectura más reciente.
    Sweep {
        flash_from: f64,
        launch: f64,
        land: f64,
        destination: Option<usize>,
        /// Se encoge en su sitio en lugar de volar hacia la papelera.
        dissolve: bool,
    },
}

#[derive(Clone, Copy)]
struct Cell {
    /// Categoría mostrada ahora; `None` mientras su valor no haya llegado.
    owner: Option<usize>,
    phase: Phase,
    flashed_at: f64,
}

impl Cell {
    /// Asienta la selección cuando el borrado se adelanta al siguiente fotograma.
    fn finish_change(&mut self) {
        if let Phase::Change { to, .. } = self.phase {
            self.owner = Some(to);
            self.phase = Phase::Settled;
        }
    }

    /// Cambia el destino sin reiniciar el vuelo cuando llega otra lectura.
    fn redirect_sweep(&mut self, to: Option<usize>) -> bool {
        let Phase::Sweep { destination, .. } = &mut self.phase else {
            return false;
        };
        *destination = to;
        true
    }
}

#[derive(Clone)]
pub struct GridSegment {
    /// Id de categoría estable: las celdas lo conservan entre distribuciones.
    pub id: usize,
    pub fraction: f64,
    pub color: &'static str,
    /// 1.0 es el color completo; un valor menor lo muestra atenuado.
    pub alpha: f64,
    pub label: String,
}

struct State {
    cells: Vec<Cell>,
    /// Token de color y tooltip por id de categoría.
    info: Vec<Option<(&'static str, String, f64)>>,
    rows: usize,
    checking: Option<f64>,
    highlighted: Option<usize>,
    /// Las cuadrículas ocultas nunca hacen tick, así que aplican cada cambio de golpe.
    instant_when_hidden: bool,
    tick: Option<gtk4::TickCallbackId>,
}

mod ratio {
    use gtk4::{glib, prelude::*, subclass::prelude::*};
    use std::cell::Cell;

    #[derive(Default)]
    pub struct RatioBox {
        pub rows: Cell<usize>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RatioBox {
        const NAME: &'static str = "MagnificoRatioBox";
        type Type = super::RatioBox;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for RatioBox {
        /// Libera los controles hijos del contenedor para completar correctamente su ciclo de
        /// vida GTK.
        fn dispose(&self) {
            if let Some(child) = self.obj().first_child() {
                child.unparent();
            }
        }
    }

    impl WidgetImpl for RatioBox {
        /// Declara el modo de negociación de tamaño para adaptar la cuadrícula al ancho
        /// disponible.
        fn request_mode(&self) -> gtk4::SizeRequestMode {
            gtk4::SizeRequestMode::HeightForWidth
        }

        /// Calcula las dimensiones requeridas para que GTK reserve espacio suficiente al mapa.
        fn measure(&self, orientation: gtk4::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let Some(child) = self.obj().first_child() else {
                return (0, 0, -1, -1);
            };
            let rows = self.rows.get().max(1) as f64;
            if orientation == gtk4::Orientation::Horizontal {
                let (min, nat, _, _) = child.measure(orientation, -1);
                return (min, nat, -1, -1);
            }
            // La altura se deriva del ancho en la misma pasada, así que el
            // primer fotograma ya es correcto.
            let width = if for_size > 0 {
                for_size
            } else {
                child.measure(gtk4::Orientation::Horizontal, -1).1
            };
            let height = (f64::from(width) * rows / super::COLS as f64).ceil() as i32;
            (height, height, -1, -1)
        }

        /// Distribuye el mapa dentro del tamaño asignado para mantener su geometría alineada
        /// con la vista.
        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            if let Some(child) = self.obj().first_child() {
                child.allocate(width, height, baseline, None);
            }
        }
    }
}

glib::wrapper! {
    /// Contiene la cuadrícula y mantiene su altura proporcional a su ancho.
    pub struct RatioBox(ObjectSubclass<ratio::RatioBox>)
        @extends gtk4::Widget;
}

impl RatioBox {
    /// Inicializa el estado y las dependencias de este componente para gestionar el mapa de
    /// celdas.
    fn new(child: &gtk4::DrawingArea, rows: usize) -> Self {
        use gtk4::subclass::prelude::ObjectSubclassIsExt;
        let frame: Self = glib::Object::new();
        frame.imp().rows.set(rows);
        frame.set_hexpand(true);
        child.set_parent(&frame);
        frame
    }
}

type HoverHandler = Rc<RefCell<Rc<dyn Fn(Option<usize>)>>>;

#[derive(Clone)]
pub struct Grid {
    /// Asigna al área su altura a partir del ancho que recibe, en la misma pasada.
    frame: RatioBox,
    area: gtk4::DrawingArea,
    state: Rc<RefCell<State>>,
    hover: HoverHandler,
}

/// A dónde van las celdas barridas.
pub struct Sweep<'a> {
    pub flights: &'a super::flight_layer::FlightLayer,
    /// El botón de la papelera; `None` disuelve las celdas donde están.
    pub target: Option<&'a gtk4::Widget>,
    /// Categoría reducida aunque la diferencia no llegue a ocupar una celda.
    pub reduced: Option<usize>,
}

impl Grid {
    /// Inicializa el estado y las dependencias de este componente para gestionar el mapa de
    /// celdas.
    pub fn new() -> Self {
        Self::with_rows(ROWS)
    }

    /// Crea una cuadrícula con un número de filas explícito para adaptar el mapa a su contexto.
    pub fn with_rows(rows: usize) -> Self {
        let area = gtk4::DrawingArea::new();
        area.set_hexpand(true);
        area.set_content_width(COLS as i32 * 2);
        area.set_content_height(rows as i32 * 2);
        area.add_css_class("pc-segmented-bar");
        // Celdas cuadradas: la altura sigue al ancho que recibe.
        let frame = RatioBox::new(&area, rows);
        let state = Rc::new(RefCell::new(State {
            cells: vec![
                Cell {
                    owner: None,
                    phase: Phase::Settled,
                    flashed_at: f64::MIN,
                };
                COLS * rows
            ],
            info: Vec::new(),
            rows,
            checking: None,
            highlighted: None,
            instant_when_hidden: false,
            tick: None,
        }));
        let hover: HoverHandler = Rc::new(RefCell::new(Rc::new(|_| {})));
        let drawn = state.clone();
        area.set_draw_func(move |area, cr, width, height| {
            draw(area, cr, width, height, &drawn.borrow());
        });
        let motion = gtk4::EventControllerMotion::new();
        let (weak, st, cb) = (area.downgrade(), state.clone(), hover.clone());
        motion.connect_motion(move |_, x, y| {
            let Some(area) = weak.upgrade() else { return };
            let id = cell_at(area.width(), area.height(), st.borrow().rows, x, y)
                .and_then(|i| st.borrow().cells[i].owner);
            let label = id.and_then(|id| {
                st.borrow()
                    .info
                    .get(id)
                    .and_then(|i| i.as_ref().map(|i| i.1.clone()))
            });
            area.set_tooltip_text(label.as_deref());
            let handler = cb.borrow().clone();
            handler(id);
        });
        let cb = hover.clone();
        motion.connect_leave(move |_| {
            let handler = cb.borrow().clone();
            handler(None);
        });
        area.add_controller(motion);
        // Un cambio de tema modifica los colores de Cairo además de los de CSS.
        let weak = area.downgrade();
        let signal = libadwaita::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(area) = weak.upgrade() {
                area.queue_draw();
            }
        });
        let signal = RefCell::new(Some(signal));
        area.connect_destroy(move |_| {
            if let Some(signal) = signal.borrow_mut().take() {
                libadwaita::StyleManager::default().disconnect(signal);
            }
        });
        Self {
            frame,
            area,
            state,
            hover,
        }
    }

    /// Devuelve el contenedor visual para integrar este componente en la interfaz.
    pub fn widget(&self) -> &RatioBox {
        &self.frame
    }

    /// Actualiza el segmento señalado para destacar la categoría bajo el puntero.
    pub fn set_hover(&self, handler: Rc<dyn Fn(Option<usize>)>) {
        *self.hover.borrow_mut() = handler;
    }

    /// Evita transiciones fuera de pantalla para mostrar el estado actualizado al recuperar la
    /// vista.
    pub fn set_instant_when_hidden(&self, on: bool) {
        self.state.borrow_mut().instant_when_hidden = on;
    }

    /// Marca los segmentos destacados para distinguir la selección del resto del mapa.
    pub fn set_highlighted(&self, id: Option<usize>) {
        if self.state.borrow().highlighted == id {
            return;
        }
        self.state.borrow_mut().highlighted = id;
        self.area.queue_draw();
    }

    /// Aplica la distribución nueva y anima las celdas que cambian de categoría; permite
    /// barrido hacia el destino o una onda de izquierda a derecha.
    pub fn update(
        &self,
        segments: Vec<GridSegment>,
        free_id: usize,
        sweep: Option<Sweep>,
        wave: bool,
    ) {
        let fractions: Vec<f64> = segments.iter().map(|s| s.fraction).collect();
        let rows = self.state.borrow().rows;
        let cells = COLS * rows;
        let target: Vec<Option<usize>> = layout(&fractions, cells)
            .into_iter()
            .map(|i| Some(segments[i].id).filter(|&id| id != PENDING))
            .collect();
        let hidden = self.state.borrow().instant_when_hidden && !self.area.is_mapped();
        let animated = libadwaita::is_animations_enabled(&self.area) && !hidden;
        let t0 = now();
        let mut rng = Rng((t0 * 1e6) as u64 | 1);
        let mut state = self.state.borrow_mut();
        let slots = segments
            .iter()
            .filter(|s| s.id != PENDING)
            .map(|s| s.id)
            .max()
            .map_or(0, |m| m + 1);
        // Una categoría que acaba de vaciarse conserva su color para las celdas
        // que todavía la están dejando, en lugar de recurrir a uno por defecto.
        let mut info = std::mem::take(&mut state.info);
        info.resize(slots.max(info.len()), None);
        state.info = info;
        for s in segments.iter().filter(|s| s.id != PENDING) {
            state.info[s.id] = Some((s.color, s.label.clone(), s.alpha));
        }
        state.highlighted = None;
        // Si el usuario confirmó antes de terminar el destello de selección,
        // partir del reparto solicitado. Los vuelos en curso mantienen su reloj.
        if sweep.is_some() {
            for cell in &mut state.cells {
                cell.finish_change();
            }
        }
        let first = state.cells.iter().all(|c| c.owner.is_none());

        // Celdas que salen de las categorías reducidas, primero las más cercanas a la papelera.
        let mut flying: Vec<(usize, f64)> = Vec::new();
        let mut layer_target = None;
        if let (Some(sweep), true, false) = (&sweep, animated, first) {
            let layer = sweep.flights;
            let point = sweep.target.map_or((0.0, 0.0), |t| layer.target_point(t));
            layer_target = sweep.target.map(|_| point);
            let mut old = vec![0usize; state.info.len().max(free_id + 1)];
            let mut new = old.clone();
            for c in &state.cells {
                if matches!(c.phase, Phase::Sweep { .. }) {
                    continue;
                }
                if let Some(o) = c.owner.filter(|&o| o < old.len()) {
                    old[o] += 1;
                }
            }
            for &o in target.iter().flatten() {
                new[o] += 1;
            }
            for id in (0..old.len()).filter(|&id| id != free_id && new[id] < old[id]) {
                let mut mine: Vec<(usize, f64)> = (0..cells)
                    .filter(|&i| {
                        state.cells[i].owner == Some(id)
                            && !matches!(state.cells[i].phase, Phase::Sweep { .. })
                    })
                    .map(|i| {
                        let d = if sweep.target.is_some() {
                            distance(&self.area, layer, i, rows, point)
                        } else {
                            0.0
                        };
                        (i, d)
                    })
                    .collect();
                mine.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
                flying.extend(mine.into_iter().take(old[id] - new[id]));
            }
            // Las franjas pueden seguir al 100 % aunque queden menos bytes.
            // Un pequeño grupo visualiza la retirada sin alterar el reparto final.
            if flying.is_empty() {
                if let Some(id) = sweep.reduced {
                    flying.extend(
                        state
                            .cells
                            .iter()
                            .enumerate()
                            .filter(|(_, c)| c.owner == Some(id) && c.phase == Phase::Settled)
                            .take(6)
                            .map(|(i, _)| (i, 0.0)),
                    );
                }
            }
            flying.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
        }
        let dissolve = sweep.as_ref().is_some_and(|s| s.target.is_none());
        // El primer elemento sale de inmediato, incluso en barridos grandes.
        let mut swept = vec![None; cells];
        for (rank, &(i, _)) in flying.iter().enumerate() {
            swept[i] = Some(t0 + launch_offset(rank, flying.len()));
        }
        // Redistribuye el resto mientras las partículas siguen en vuelo.
        let base = t0;
        #[allow(clippy::needless_range_loop)]
        for i in 0..cells {
            let to = target.get(i).copied().flatten();
            if !animated {
                state.cells[i] = Cell {
                    owner: to,
                    phase: Phase::Settled,
                    flashed_at: f64::MIN,
                };
                continue;
            }
            if let Some(launch) = swept[i] {
                let land = launch + if dissolve { DISSOLVE } else { FLIGHT };
                let from = state.cells[i]
                    .owner
                    .and_then(|o| state.info.get(o).and_then(Option::as_ref))
                    .map_or("pc_chart_else", |i| i.0);
                state.cells[i].phase = Phase::Sweep {
                    flash_from: t0,
                    launch,
                    land,
                    destination: to,
                    dissolve,
                };
                if let (Some(sweep), Some(point), Some(target)) =
                    (&sweep, layer_target, sweep.as_ref().and_then(|s| s.target))
                {
                    if let Some(origin) = cell_center(&self.area, sweep.flights, i, rows) {
                        sweep
                            .flights
                            .launch(origin, point, from, launch, FLIGHT, target);
                    }
                }
                continue;
            }
            if state.cells[i].redirect_sweep(to) {
                continue;
            }
            if let Phase::Change { to: planned, .. } = state.cells[i].phase {
                if Some(planned) == to {
                    continue;
                }
            }
            if state.cells[i].owner == to {
                state.cells[i].phase = Phase::Settled;
                continue;
            }
            match to {
                Some(to) => {
                    // Una onda se mueve de izquierda a derecha; si no, las celdas eligen cualquier momento.
                    let at = base
                        + if wave {
                            (i / rows) as f64 / COLS as f64 * SCATTER
                        } else {
                            rng.double_range(0.0, SCATTER)
                        };
                    state.cells[i].phase = Phase::Change { at, to };
                }
                to => {
                    state.cells[i].owner = to;
                    state.cells[i].phase = Phase::Settled;
                }
            }
        }
        let busy = state.checking.is_some()
            || animated
                && state
                    .cells
                    .iter()
                    .any(|c| c.phase != Phase::Settled || c.owner.is_none());
        drop(state);
        self.area.queue_draw();
        if busy {
            self.start_tick();
        } else if let Some(tick) = self.state.borrow_mut().tick.take() {
            tick.remove();
        }
    }

    /// Activa la onda sin cambiar los propietarios de las celdas.
    pub fn set_checking(&self, active: bool) {
        self.state.borrow_mut().checking = active.then(now);
        if active {
            self.start_tick();
        }
        self.area.queue_draw();
    }

    fn start_tick(&self) {
        if self.state.borrow().tick.is_some() {
            return;
        }
        let state = self.state.clone();
        let last_step = std::cell::Cell::new(None);
        let id = self.area.add_tick_callback(move |area, _| {
            let t = now();
            let mut moving = false;
            let mut pending = false;
            {
                let mut state = state.borrow_mut();
                moving |= state.checking.is_some();
                for c in &mut state.cells {
                    match c.phase {
                        Phase::Change { at, to } if t >= at => {
                            c.owner = Some(to);
                            c.flashed_at = at;
                            c.phase = Phase::Settled;
                        }
                        Phase::Sweep {
                            land, destination, ..
                        } if t >= land => {
                            c.owner = destination;
                            c.flashed_at = land;
                            c.phase = Phase::Settled;
                        }
                        _ => {}
                    }
                    moving |= c.phase != Phase::Settled || t - c.flashed_at < FLASH;
                    pending |= c.owner.is_none();
                }
            }
            // El brillo de las celdas pendientes solo cambia once veces por segundo.
            let step = (t * 11.0) as u64;
            if moving || !pending || last_step.get() != Some(step) {
                area.queue_draw();
            }
            last_step.set(Some(step));
            if moving || pending {
                glib::ControlFlow::Continue
            } else {
                state.borrow_mut().tick = None;
                glib::ControlFlow::Break
            }
        });
        self.state.borrow_mut().tick = Some(id);
    }
}

/// Calcula el rectángulo de una celda para compartir su posición entre dibujo e interacción.
fn cell_geometry(width: i32, height: i32, rows: usize) -> (f64, f64, f64) {
    // El ancho decide el tamaño. La altura se actualiza un fotograma más tarde,
    // así que usarla aquí dibujaría una cuadrícula minúscula un instante al arrancar.
    let size = ((f64::from(width) - GAP * (COLS as f64 - 1.0)) / COLS as f64).max(1.0);
    let used_h = size * rows as f64 + GAP * (rows as f64 - 1.0);
    (size, 0.0, ((f64::from(height) - used_h) / 2.0).max(0.0))
}

/// Localiza la celda bajo una coordenada para detectar qué categoría señala el usuario.
fn cell_at(width: i32, height: i32, rows: usize, x: f64, y: f64) -> Option<usize> {
    let (size, ox, oy) = cell_geometry(width, height, rows);
    let col = ((x - ox) / (size + GAP)).floor();
    let row = ((y - oy) / (size + GAP)).floor();
    ((0.0..COLS as f64).contains(&col) && (0.0..rows as f64).contains(&row))
        .then(|| col as usize * rows + row as usize)
}

/// Obtiene el centro de una celda para usarlo como origen o destino de las animaciones.
fn cell_center(
    area: &gtk4::DrawingArea,
    layer: &super::flight_layer::FlightLayer,
    index: usize,
    rows: usize,
) -> Option<(f64, f64, f64)> {
    let (size, ox, oy) = cell_geometry(area.width(), area.height(), rows);
    let (col, row) = (index / rows, index % rows);
    let x = ox + col as f64 * (size + GAP) + size / 2.0;
    let y = oy + row as f64 * (size + GAP) + size / 2.0;
    let point = area.compute_point(
        layer.widget(),
        &gtk4::graphene::Point::new(x as f32, y as f32),
    )?;
    Some((f64::from(point.x()), f64::from(point.y()), size))
}

/// Calcula la separación entre posiciones para ordenar o interpolar los movimientos del mapa.
fn distance(
    area: &gtk4::DrawingArea,
    layer: &super::flight_layer::FlightLayer,
    index: usize,
    rows: usize,
    target: (f64, f64),
) -> f64 {
    cell_center(area, layer, index, rows)
        .map(|(x, y, _)| (x - target.0).hypot(y - target.1))
        .unwrap_or(f64::MAX)
}

/// Resuelve un valor del tema para usar colores coherentes en el dibujo de la cuadrícula.
pub(super) fn lookup(area: &gtk4::DrawingArea, token: &str) -> gtk4::gdk::RGBA {
    let dark = area
        .root()
        .is_some_and(|r| r.has_css_class("magnifico-dark"));
    let token = if dark {
        token.replacen("pc_", "pc_dark_", 1)
    } else {
        token.to_string()
    };
    area.style_context()
        .lookup_color(&token)
        .unwrap_or_else(|| gtk4::gdk::RGBA::new(0.5, 0.5, 0.5, 1.0))
}

/// Genera una variación estable para distribuir los efectos visuales sin cambios arbitrarios
/// entre fotogramas.
fn hash(a: usize, b: u64) -> f64 {
    let mut x =
        (a as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 29;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 32;
    (x % 1000) as f64 / 1000.0
}

/// Un frente diagonal con una estela más larga que el borde de ataque.
fn wave(elapsed: f64, column: usize, row: usize, rows: usize) -> f64 {
    let x = column as f64 / COLS as f64 + 0.065 * row as f64 / rows as f64;
    let distance = (elapsed / 0.9).fract() * 1.4 - 0.08 - x;
    let width = if distance < 0.0 { 0.065 } else { 0.24 };
    (1.0 - distance.abs() / width).max(0.0).powi(2)
}

fn draw(
    area: &gtk4::DrawingArea,
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    state: &State,
) {
    let t = now();
    let rows = state.rows;
    let (size, ox, oy) = cell_geometry(width, height, rows);
    // Solo las cuatro esquinas exteriores están redondeadas.
    let (w, h) = (
        size * COLS as f64 + GAP * (COLS as f64 - 1.0),
        size * rows as f64 + GAP * (rows as f64 - 1.0),
    );
    let r = CORNER;
    cr.new_sub_path();
    cr.arc(ox + w - r, oy + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(ox + w - r, oy + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(
        ox + r,
        oy + h - r,
        r,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        ox + r,
        oy + r,
        r,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();
    cr.clip();
    let colors: Vec<_> = state
        .info
        .iter()
        .map(|i| i.as_ref().map(|i| (lookup(area, i.0), i.2)))
        .collect();
    let pending = lookup(area, "pc_chart_free");
    let step = (t * 11.0) as u64;
    for (i, cell) in state.cells.iter().enumerate() {
        let x = ox + (i / rows) as f64 * (size + GAP);
        let y = oy + (i % rows) as f64 * (size + GAP);
        let mut white = (1.0 - (t - cell.flashed_at) / FLASH).clamp(0.0, 1.0);
        let shown = match cell.phase {
            Phase::Sweep {
                launch,
                land,
                dissolve: true,
                ..
            } => {
                if t >= land {
                    continue;
                }
                if t >= launch {
                    // Se encoge y se desvanece donde está.
                    let s = ((t - launch) / (land - launch)).clamp(0.0, 1.0);
                    let k = 1.0 - s * s * (3.0 - 2.0 * s);
                    let (color, alpha) = match cell
                        .owner
                        .and_then(|o| colors.get(o))
                        .and_then(Option::as_ref)
                    {
                        Some((color, alpha)) => (color, *alpha),
                        None => (&pending, 0.4),
                    };
                    let side = size * k;
                    cr.set_source_rgba(
                        f64::from(color.red()),
                        f64::from(color.green()),
                        f64::from(color.blue()),
                        alpha * k,
                    );
                    cr.rectangle(x + (size - side) / 2.0, y + (size - side) / 2.0, side, side);
                    let _ = cr.fill();
                    continue;
                }
                cell.owner
            }
            Phase::Sweep {
                flash_from, launch, ..
            } => {
                if t >= launch {
                    continue; // un hueco hasta que la celda aterriza
                }
                // Un único destello suave anticipa la salida.
                white = white.max(
                    0.65 * ((t - flash_from) / (launch - flash_from).max(0.001)).clamp(0.0, 1.0),
                );
                cell.owner
            }
            _ => cell.owner,
        };
        let (color, mut alpha) = match shown.and_then(|o| colors.get(o)).and_then(Option::as_ref) {
            Some((color, alpha)) => (color, *alpha),
            None => (&pending, 0.2 + 0.45 * hash(i, step)),
        };
        if shown.is_some_and(|o| state.highlighted.is_some_and(|h| h != o)) {
            alpha = 0.28;
        }
        // Luz vertical estable sin crear patrones Cairo en cada fotograma.
        if shown.is_some() {
            white = white.max(0.12 * (1.0 - (i % rows) as f64 / rows as f64));
        }
        let mut inset = 0.0;
        if let Some(start) = state.checking {
            let light = wave(t - start, i / rows, i % rows, rows);
            white = white.max(light * 0.85);
            alpha += (1.0 - alpha) * light;
            inset = size * 0.14 * light;
        }
        let mix = |c: f32| f64::from(c) * (1.0 - white) + white;
        cr.set_source_rgba(
            mix(color.red()),
            mix(color.green()),
            mix(color.blue()),
            alpha,
        );
        cr.rectangle(x + inset, y + inset, size - 2.0 * inset, size - 2.0 * inset);
        let _ = cr.fill();
    }
}

/// Limita la espera entre salidas y la duración total de la secuencia.
fn launch_offset(rank: usize, count: usize) -> f64 {
    rank as f64 * (STAGGER / count.max(1) as f64).min(0.045)
}

#[cfg(test)]
mod tests {
    use super::*;
    const CELLS: usize = COLS * ROWS;

    #[test]
    fn wave_crosses_both_maps_and_loops_without_a_flash() {
        for rows in [ROWS, STRIP_ROWS] {
            for column in 0..COLS {
                for row in 0..rows {
                    assert_eq!(wave(0.0, column, row, rows), 0.0);
                    assert_eq!(wave(0.899, column, row, rows), 0.0);
                    assert!(
                        (0..80).any(|frame| wave(frame as f64 / 100.0, column, row, rows) > 0.8)
                    );
                }
            }
        }
    }

    #[test]
    fn immediate_removal_uses_pending_selection() {
        let mut cell = Cell {
            owner: Some(10),
            phase: Phase::Change { at: 1.0, to: 3 },
            flashed_at: 0.0,
        };
        cell.finish_change();
        assert_eq!(cell.owner, Some(3));
        assert!(matches!(cell.phase, Phase::Settled));
    }

    #[test]
    fn consecutive_updates_keep_the_original_landing_time() {
        let mut cell = Cell {
            owner: Some(1),
            flashed_at: 0.0,
            phase: Phase::Sweep {
                flash_from: 0.0,
                launch: 0.1,
                land: 0.4,
                destination: Some(2),
                dissolve: false,
            },
        };
        assert!(cell.redirect_sweep(None));
        assert!(cell.redirect_sweep(Some(3)));
        assert!(matches!(
            cell.phase,
            Phase::Sweep {
                launch: 0.1,
                land: 0.4,
                destination: Some(3),
                ..
            }
        ));
    }

    #[test]
    fn sweep_starts_immediately_and_remains_visible_without_blocking() {
        for count in 1..=CELLS {
            assert_eq!(launch_offset(0, count), 0.0);
            for duration in [FLIGHT, DISSOLVE] {
                assert!((0.65..=1.21).contains(&(launch_offset(count - 1, count) + duration)));
            }
        }
    }

    /// Verifica que el reparto de categorías ocupa toda la cuadrícula.
    #[test]
    fn allocation_always_fills_the_grid() {
        for fractions in [
            vec![
                0.285, 0.222, 0.139, 0.127, 0.069, 0.035, 0.02, 0.013, 0.009, 0.081,
            ],
            vec![1.0],
            vec![0.0001, 0.9999],
            vec![0.5, 0.5, 0.0],
        ] {
            let counts = allocate(&fractions, CELLS);
            assert_eq!(counts.iter().sum::<usize>(), CELLS, "{fractions:?}");
        }
        assert_eq!(allocate(&[0.0, 0.0], CELLS), vec![0, 0]);
    }

    /// Verifica que los segmentos pequeños conservan al menos una celda.
    #[test]
    fn tiny_segments_keep_one_cell() {
        let counts = allocate(&[0.0001, 0.9999], CELLS);
        assert_eq!(counts, vec![1, CELLS - 1]);
    }

    /// Verifica que las celdas se ordenan de acuerdo con sus segmentos.
    #[test]
    fn layout_orders_cells_by_segment() {
        let owner = layout(&[0.5, 0.25, 0.25], CELLS);
        assert_eq!(owner.len(), CELLS);
        assert_eq!(owner[0], 0);
        assert_eq!(owner[CELLS - 1], 2);
        assert!(owner.windows(2).all(|w| w[0] <= w[1]));
    }
}
