//! Instantáneas compartidas para el resumen, la barra lateral y ambas páginas de revisión.
//! Las visitas reutilizan un análisis completado; solo los análisis explícitos lo sustituyen.
use crate::services::{
    self,
    app_leftovers::{self, AppLeftover, Status},
    app_uninstall::{self, InstalledApp},
    removal_update::RemovalUpdate,
    review_items::{self, ReviewItem},
    FileKind, FoundFile,
};
use gio::prelude::*;
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

#[cfg(test)]
use std::sync::atomic::AtomicUsize;
pub const DEFAULT_MINIMUM: u64 = 200_000_000;
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    LargeFiles,
    Apps,
    Models,
    Games,
}
impl Kind {
    /// Asocia cada inventario a una posición estable para almacenar su estado compartido.
    fn index(self) -> usize {
        match self {
            Self::LargeFiles => 0,
            Self::Apps => 1,
            Self::Models => 2,
            Self::Games => 3,
        }
    }
}
#[derive(Clone, Default)]
pub struct Thumbnail {
    pub pixels: Arc<[u8]>,
    pub width: i32,
    pub height: i32,
    pub stride: usize,
    pub alpha: bool,
}
#[derive(Clone, Default)]
pub struct FilePreview {
    pub thumbnail: Option<Thumbnail>,
    pub icon: Option<String>,
}
#[derive(Clone, Default)]
pub struct LargeInventory {
    pub groups: Vec<Vec<PathBuf>>,
    pub files: Vec<FoundFile>,
    pub duplicates: HashSet<PathBuf>,
    pub previews: HashMap<PathBuf, Arc<FilePreview>>,
}
#[derive(Clone, Default)]
pub struct ItemInventory {
    pub items: Vec<ReviewItem>,
    /// Portadas decodificadas indexadas por la ubicación del elemento.
    pub covers: HashMap<PathBuf, Arc<Thumbnail>>,
}
impl ItemInventory {
    /// Obtiene el espacio contabilizado para alimentar los resúmenes del inventario.
    pub fn bytes(&self) -> u64 {
        self.items.iter().map(|i| i.bytes).sum()
    }
}
#[derive(Clone, Default)]
pub struct AppInventory {
    pub apps: Vec<InstalledApp>,
    pub leftovers: Vec<AppLeftover>,
}
impl LargeInventory {
    /// Conserva la copia preferida mientras al menos dos rutas sigan presentes.
    pub fn keep_copies(&self) -> HashSet<PathBuf> {
        self.groups
            .iter()
            .filter_map(|g| g.first().cloned())
            .collect()
    }

    /// Si desapareció o cambió la copia reservada, omite su grupo antes de borrar.
    /// Solo se ejecuta en el hilo de trabajo.
    pub fn unprotected_copies(&self, keep: &HashSet<PathBuf>) -> HashSet<PathBuf> {
        let valid: HashSet<_> = self
            .files
            .iter()
            .filter(|f| keep.contains(&f.path) && f.unchanged())
            .map(|f| &f.path)
            .collect();
        self.groups
            .iter()
            .filter(|group| !group.iter().any(|path| valid.contains(path)))
            .flatten()
            .cloned()
            .collect()
    }

    /// Respeta la carpeta elegida y reserva siempre una ruta por grupo.
    pub fn preferred_copies(&self, folder: Option<&std::path::Path>) -> HashSet<PathBuf> {
        let Some(folder) = folder else {
            return self.keep_copies();
        };
        self.groups
            .iter()
            .filter_map(|paths| {
                paths
                    .iter()
                    .find(|path| path.parent() == Some(folder))
                    .or_else(|| paths.first())
                    .cloned()
            })
            .collect()
    }

    /// Obtiene el espacio contabilizado para alimentar los resúmenes del inventario.
    pub fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
}
impl AppInventory {
    /// Obtiene los bytes de aplicaciones para alimentar el resumen sin repetir el inventario.
    pub fn app_bytes(&self) -> u64 {
        self.apps.iter().map(InstalledApp::size).sum()
    }
    /// Obtiene los bytes de restos para mantener su resumen separado de las aplicaciones
    /// instaladas.
    pub fn leftover_bytes(&self) -> u64 {
        self.leftovers.iter().map(AppLeftover::size).sum()
    }
}
#[derive(Clone)]
enum Inventory {
    Large(Arc<LargeInventory>),
    Apps(Arc<AppInventory>),
    Items(Arc<ItemInventory>),
}
#[derive(Default)]
struct Slot {
    inventory: Option<Inventory>,
    loading: bool,
    error: Option<String>,
    revision: u64,
    pending: RemovalUpdate,
}
type Job = Arc<dyn Fn(Kind, u64, &AtomicBool) -> Result<Inventory, String> + Send + Sync>;
struct State {
    summary_present: std::cell::Cell<bool>,
    slots: RefCell<[Slot; 4]>,
    minimum: Cell<u64>,
    listeners: RefCell<Vec<Rc<dyn Fn()>>>,
    job: Job,
    cancel: Arc<AtomicBool>,
}
impl Drop for State {
    /// Libera los recursos asociados al valor para no dejar trabajo ni permisos retenidos.
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
#[derive(Clone)]
pub struct ReviewScanStore(Rc<State>);
#[derive(Clone)]
pub struct WeakReviewScanStore(std::rc::Weak<State>);
impl WeakReviewScanStore {
    /// Recupera el componente si sigue existiendo para ejecutar una acción sin retenerlo
    /// indefinidamente.
    pub fn upgrade(&self) -> Option<ReviewScanStore> {
        self.0.upgrade().map(ReviewScanStore)
    }
}
impl ReviewScanStore {
    /// Inicializa el estado y las dependencias de este componente para gestionar el inventario
    /// compartido de revisión.
    pub fn new() -> Self {
        let media = std::sync::Mutex::new(MediaCache::default());
        Self::with_job(Arc::new(move |kind, minimum, cancel| {
            scan(kind, minimum, cancel, &media)
        }))
    }
    /// Crea el estado con una tarea de análisis configurable para compartir el mismo flujo de
    /// ejecución.
    fn with_job(job: Job) -> Self {
        Self(Rc::new(State {
            summary_present: std::cell::Cell::new(false),
            slots: RefCell::new(Default::default()),
            minimum: Cell::new(DEFAULT_MINIMUM),
            listeners: RefCell::default(),
            job,
            cancel: Arc::new(AtomicBool::new(false)),
        }))
    }
    /// Crea una referencia débil para observar el componente sin prolongar su ciclo de vida.
    pub fn downgrade(&self) -> WeakReviewScanStore {
        WeakReviewScanStore(Rc::downgrade(&self.0))
    }
    /// Devuelve la instantánea de archivos grandes para compartirla entre la página y el
    /// resumen.
    pub fn large(&self) -> Option<Arc<LargeInventory>> {
        match &self.0.slots.borrow()[0].inventory {
            Some(Inventory::Large(v)) => Some(v.clone()),
            _ => None,
        }
    }
    /// Devuelve la instantánea de aplicaciones para reutilizar el mismo inventario en todas las
    /// vistas.
    pub fn apps(&self) -> Option<Arc<AppInventory>> {
        match &self.0.slots.borrow()[1].inventory {
            Some(Inventory::Apps(v)) => Some(v.clone()),
            _ => None,
        }
    }
    /// Devuelve la instantánea de juegos o modelos para mantener consistente su revisión.
    pub fn items(&self, kind: Kind) -> Option<Arc<ItemInventory>> {
        match &self.0.slots.borrow()[kind.index()].inventory {
            Some(Inventory::Items(v)) => Some(v.clone()),
            _ => None,
        }
    }
    /// Consulta si hay un análisis pendiente para mostrar su indicador de carga.
    pub fn loading(&self, kind: Kind) -> bool {
        self.0.slots.borrow()[kind.index()].loading
    }
    /// Consulta el último error de análisis para comunicarlo sin perder el estado compartido.
    pub fn error(&self, kind: Kind) -> Option<String> {
        self.0.slots.borrow()[kind.index()].error.clone()
    }
    /// Consulta si hay trabajo en curso para evitar operaciones incompatibles.
    pub fn busy(&self) -> bool {
        self.0.slots.borrow().iter().any(|s| s.loading)
    }
    /// Consulta el tamaño mínimo aplicado para determinar el alcance del inventario de archivos
    /// grandes.
    pub fn minimum(&self) -> u64 {
        self.0.minimum.get()
    }
    /// Registra un observador para avisarle cuando cambie el estado compartido.
    pub fn subscribe(&self, listener: impl Fn() + 'static) {
        self.0.listeners.borrow_mut().push(Rc::new(listener));
    }
    /// Avisa a los observadores para que las vistas compartidas reflejen el estado actualizado.
    fn notify(&self) {
        let listeners = self.0.listeners.borrow().clone();
        for listener in listeners {
            listener();
        }
    }
    /// Retira rutas del inventario disponible sin iniciar trabajos para reflejar eliminaciones
    /// externas confirmadas.
    pub fn forget_paths(&self, paths: &[PathBuf]) {
        self.apply_removed(&RemovalUpdate {
            paths: paths.iter().cloned().collect(),
            ..Default::default()
        });
    }
    /// Descuenta las eliminaciones confirmadas para actualizar el estado sin repetir el
    /// análisis.
    pub fn apply_removed(&self, update: &RemovalUpdate) {
        if update.paths.is_empty() && update.uninstalled.is_empty() {
            return;
        }
        let started = std::time::Instant::now();
        let mut changed = false;
        {
            let mut slots = self.0.slots.borrow_mut();
            for slot in slots.iter_mut() {
                // Un análisis antiguo no debe volver a incluir entradas ya borradas con éxito.
                if slot.loading {
                    slot.revision += 1;
                    if slot.inventory.is_none() {
                        slot.pending.merge(update.clone());
                    }
                }
                if let Some(inventory) = &mut slot.inventory {
                    changed |= inventory.remove(update);
                }
            }
        }
        if changed {
            self.notify();
        }
        tracing::debug!(
            elapsed_us = started.elapsed().as_micros() as u64,
            changed,
            "forget_paths"
        );
    }
    /// Registra si existe un resumen previo para coordinar su presentación con el inventario.
    pub fn set_summary_present(&self, present: bool) {
        if self.0.summary_present.replace(present) != present {
            self.notify();
        }
    }
    /// Indica si existe un resumen previo para decidir qué estado inicial mostrar.
    pub fn has_summary(&self) -> bool {
        self.0.summary_present.get()
    }
    /// Solicita los análisis de todas las categorías para actualizar el inventario completo.
    pub fn request_all(&self, force: bool) {
        self.request(Kind::LargeFiles, force);
        self.request(Kind::Apps, force);
        self.request(Kind::Models, force);
        self.request(Kind::Games, force);
    }
    /// Escalona los análisis de categorías para evitar iniciarlos todos a la vez.
    pub fn request_all_staggered(&self, force: bool) {
        self.request_delayed(
            Kind::LargeFiles,
            force,
            750 + Kind::LargeFiles.index() as u64 * 250,
        );
        self.request_delayed(Kind::Apps, force, 750 + Kind::Apps.index() as u64 * 250);
        self.request_delayed(Kind::Models, force, 750 + Kind::Models.index() as u64 * 250);
        self.request_delayed(Kind::Games, force, 750 + Kind::Games.index() as u64 * 250);
    }
    /// Solicita el inventario de archivos grandes con su umbral para actualizar esa categoría
    /// compartida.
    pub fn request_large(&self, minimum: u64, force: bool) {
        if self.loading(Kind::LargeFiles) {
            return;
        }
        let changed = self.0.minimum.replace(minimum) != minimum;
        self.request(Kind::LargeFiles, force || changed);
    }
    /// Solicita un análisis del inventario para actualizar los resultados compartidos.
    pub fn request(&self, kind: Kind, force: bool) {
        self.request_delayed(kind, force, 0);
    }
    /// Programa el análisis con un retraso para distribuir la carga de trabajo.
    fn request_delayed(&self, kind: Kind, force: bool, delay_ms: u64) {
        {
            let mut slots = self.0.slots.borrow_mut();
            let slot = &mut slots[kind.index()];
            if slot.loading || (!force && slot.inventory.is_some()) {
                return;
            }
            slot.loading = true;
            slot.pending = RemovalUpdate::default();
            slot.error = None;
        }
        self.notify();
        let revision = self.0.slots.borrow()[kind.index()].revision;
        let job = self.0.job.clone();
        let cancel = self.0.cancel.clone();
        let minimum = self.minimum();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            let _permit = services::scan_jobs::acquire();
            let _ = tx.send_blocking(job(kind, minimum, &cancel));
        });
        let weak = self.downgrade();
        glib::spawn_future_local(async move {
            let result = rx.recv().await;
            if let Some(store) = weak.upgrade() {
                {
                    let mut slots = store.0.slots.borrow_mut();
                    let slot = &mut slots[kind.index()];
                    slot.loading = false;
                    match result {
                        Ok(Ok(mut inventory)) => {
                            if slot.revision == revision || slot.inventory.is_none() {
                                if slot.revision != revision {
                                    inventory.remove(&slot.pending);
                                }
                                slot.inventory = Some(inventory);
                            }
                        }
                        Ok(Err(error)) => slot.error = Some(error),
                        Err(error) => slot.error = Some(error.to_string()),
                    }
                }
                store.notify();
            }
        });
    }
}
impl Inventory {
    /// Retira elementos confirmados de la instantánea para conservar únicamente los objetivos
    /// pendientes.
    fn remove(&mut self, update: &RemovalUpdate) -> bool {
        let affected =
            |path: &std::path::Path| update.removes(path) || update.bytes_under(path) > 0;
        match self {
            Self::Large(snapshot) => {
                if !snapshot.files.iter().any(|f| update.removes(&f.path)) {
                    return false;
                }
                let inventory = Arc::make_mut(snapshot);
                inventory.files.retain(|f| !update.removes(&f.path));
                inventory.groups.retain_mut(|group| {
                    group.retain(|path| !update.removes(path));
                    group.len() > 1
                });
                inventory.duplicates = inventory.groups.iter().flatten().cloned().collect();
                inventory.previews.retain(|p, _| !update.removes(p));
            }
            Self::Items(snapshot) => {
                if !snapshot.items.iter().any(|i| {
                    update.removes(&i.location) || i.targets.iter().any(|t| affected(&t.path))
                }) {
                    return false;
                }
                let inventory = Arc::make_mut(snapshot);
                let mut relocated = Vec::new();
                inventory.items.retain_mut(|item| {
                    if item.targets.is_empty() {
                        return !update.removes(&item.location);
                    }
                    remove_targets(&mut item.targets, update);
                    item.bytes = item.targets.iter().map(|t| t.size).sum();
                    if item.targets.is_empty() {
                        return false;
                    }
                    if update.removes(&item.location) {
                        let previous =
                            std::mem::replace(&mut item.location, item.targets[0].path.clone());
                        relocated.push((previous, item.location.clone()));
                    }
                    true
                });
                for (previous, location) in relocated {
                    if let Some(cover) = inventory.covers.remove(&previous) {
                        inventory.covers.insert(location, cover);
                    }
                }
                if !inventory.covers.is_empty() {
                    let locations: HashSet<_> =
                        inventory.items.iter().map(|i| &i.location).collect();
                    inventory.covers.retain(|path, _| locations.contains(path));
                }
            }
            Self::Apps(snapshot) => {
                if !snapshot.apps.iter().any(|a| {
                    update.uninstalled.contains(&a.id)
                        || a.targets
                            .iter()
                            .chain(&a.data_targets)
                            .any(|t| affected(&t.path))
                }) && !snapshot
                    .leftovers
                    .iter()
                    .any(|a| a.locations.iter().any(|l| affected(&l.target.path)))
                {
                    return false;
                }
                let inventory = Arc::make_mut(snapshot);
                let mut leftovers = Vec::new();
                inventory.apps.retain_mut(|app| {
                    let removed = remove_targets(&mut app.targets, update);
                    app.bytes = app.bytes.saturating_sub(removed);
                    remove_targets(&mut app.data_targets, update);
                    app.data_bytes = app.data_targets.iter().map(|t| t.size).sum();
                    if update.uninstalled.contains(&app.id)
                        || (matches!(app.removal, app_uninstall::Removal::Trash)
                            && app.targets.is_empty())
                    {
                        if !app.data_targets.is_empty() {
                            leftovers.push(AppLeftover {
                                key: app.id.clone(),
                                name: app.name.clone(),
                                icon: app.icon.clone(),
                                status: Status::NotInstalled,
                                confidence: app_leftovers::Confidence::High,
                                removed_on: Some(chrono::Utc::now().date_naive().to_string()),
                                locations: app
                                    .data_targets
                                    .iter()
                                    .cloned()
                                    .map(|target| app_leftovers::Location {
                                        target,
                                        modified: None,
                                        complete: true,
                                    })
                                    .collect(),
                            });
                        }
                        return false;
                    }
                    true
                });
                inventory.leftovers.iter_mut().for_each(|app| {
                    app.locations.retain_mut(|location| {
                        if update.removes(&location.target.path) {
                            return false;
                        }
                        location.target.size = location
                            .target
                            .size
                            .saturating_sub(update.bytes_under(&location.target.path));
                        true
                    });
                });
                inventory.leftovers.retain(|a| !a.locations.is_empty());
                inventory.leftovers.extend(leftovers);
            }
        }
        true
    }
}
/// Descuenta los objetivos retirados y sus tamaños para aplicar resultados parciales al
/// inventario.
fn remove_targets(targets: &mut Vec<services::TrashTarget>, update: &RemovalUpdate) -> u64 {
    let mut removed = 0;
    targets.retain_mut(|target| {
        if update.removes(&target.path) {
            removed += target.size;
            false
        } else {
            let bytes = if target.kind == services::StorageNodeKind::Directory {
                target.size.min(update.bytes_under(&target.path))
            } else {
                0
            };
            target.size -= bytes;
            removed += bytes;
            true
        }
    });
    removed
}

// Los píxeles decodificados en caché se comparten entre instantáneas. Las comprobaciones de
// metadatos y la decodificación se ejecutan en el hilo de trabajo del análisis; los archivos
// cambiados solo sustituyen su propia entrada de caché.
#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    modified: std::time::SystemTime,
    bytes: u64,
}
impl Stamp {
    /// Obtiene una instantánea del estado bajo su mecanismo de sincronización para compartir
    /// una lectura coherente.
    fn read(path: &std::path::Path) -> Option<Self> {
        let metadata = std::fs::metadata(path).ok()?;
        Some(Self {
            modified: metadata.modified().ok()?,
            bytes: metadata.len(),
        })
    }
}
type MediaEntries<T> = HashMap<PathBuf, (Option<Stamp>, Option<Arc<T>>)>;
struct DecodedCache<T> {
    entries: MediaEntries<T>,
}
impl<T> Default for DecodedCache<T> {
    /// Construye los valores iniciales de este tipo para disponer de una configuración de
    /// referencia en el inventario compartido de revisión.
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
}
impl<T> DecodedCache<T> {
    /// Conserva los elementos no retirados para actualizar la instantánea sin repetir el
    /// análisis.
    fn retain(&mut self, keep: impl FnMut(&PathBuf, &mut (Option<Stamp>, Option<Arc<T>>)) -> bool) {
        self.entries.retain(keep);
    }
    /// Reutiliza la imagen decodificada mientras sus metadatos no cambien para evitar trabajo
    /// repetido en las filas.
    fn get_or_decode(
        &mut self,
        path: &std::path::Path,
        decode: impl FnOnce() -> Option<T>,
    ) -> Option<Arc<T>> {
        let stamp = Stamp::read(path);
        if let Some((previous, value)) = self.entries.get(path) {
            if stamp.is_some() && stamp == *previous {
                return value.clone();
            }
        }
        let value = decode().map(Arc::new);
        self.entries
            .insert(path.to_path_buf(), (stamp, value.clone()));
        value
    }
}
#[derive(Default)]
struct MediaCache {
    previews: DecodedCache<FilePreview>,
    covers: [DecodedCache<Thumbnail>; 2],
}

/// Ejecuta el análisis de la categoría solicitada para publicar una instantánea compartida.
fn scan(
    kind: Kind,
    minimum: u64,
    cancel: &AtomicBool,
    media: &std::sync::Mutex<MediaCache>,
) -> Result<Inventory, String> {
    let home = dirs::home_dir()
        .ok_or_else(|| crate::i18n::tr("Scan could not finish. Try scanning again."))?;
    match kind {
        Kind::LargeFiles => {
            // Con un disco elegido se busca en ese disco; si no tiene la carpeta personal, en
            // su punto de montaje.
            let mut files = Vec::new();
            let mut groups = Vec::new();
            for root in services::disk_scope::user_roots(&home) {
                let (large, copies) = services::scan_large(
                    &root,
                    minimum,
                    &services::DuplicateProgress::default(),
                    cancel,
                );
                files.extend(large);
                groups.extend(copies);
            }
            let group_paths = groups
                .iter()
                .map(|g| g.files.iter().map(|f| f.path.clone()).collect())
                .collect();
            let duplicates = groups
                .iter()
                .flat_map(|g| g.files.iter().map(|f| f.path.clone()))
                .collect();
            let mut seen: HashSet<_> = files.iter().map(|f| f.path.clone()).collect();
            for file in groups.into_iter().flat_map(|g| g.files) {
                if seen.insert(file.path.clone()) {
                    files.push(file);
                }
            }
            let mut media = media.lock().unwrap();
            media.previews.retain(|path, _| seen.contains(path));
            let previews = files
                .iter()
                .map(|f| {
                    (
                        f.path.clone(),
                        media
                            .previews
                            .get_or_decode(&f.path, || Some(preview(f)))
                            .unwrap(),
                    )
                })
                .collect();
            Ok(Inventory::Large(Arc::new(LargeInventory {
                groups: group_paths,
                files,
                duplicates,
                previews,
            })))
        }
        Kind::Apps => {
            let all = app_leftovers::scan(&home, cancel)?;
            let mut apps = app_uninstall::scan(&home, &all, cancel);
            let on_disk = |path: &std::path::Path| services::disk_scope::includes(path);
            apps.retain(|app| {
                app.targets
                    .iter()
                    .chain(&app.data_targets)
                    .any(|target| on_disk(&target.path))
            });
            let leftovers = all
                .into_iter()
                .filter(|l| l.status == Status::NotInstalled)
                .filter_map(|mut leftover| {
                    leftover.locations.retain(|l| on_disk(&l.target.path));
                    (!leftover.locations.is_empty()).then_some(leftover)
                })
                .collect();
            Ok(Inventory::Apps(Arc::new(AppInventory { apps, leftovers })))
        }
        Kind::Models | Kind::Games => {
            let mut items = match kind {
                Kind::Models => review_items::scan_models(&home, cancel),
                _ => review_items::scan_games(&home, cancel),
            };
            items.retain(|item| services::disk_scope::includes(&item.location));
            let mut media = media.lock().unwrap();
            let cache = &mut media.covers[usize::from(matches!(kind, Kind::Games))];
            cache.retain(|path, _| items.iter().any(|i| i.icon.as_ref() == Some(path)));
            let covers = items
                .iter()
                .filter_map(|item| {
                    let path = item.icon.as_deref()?;
                    let cover = cache.get_or_decode(path, || decode_cover(path))?;
                    Some((item.location.clone(), cover))
                })
                .collect();
            Ok(Inventory::Items(Arc::new(ItemInventory { items, covers })))
        }
    }
}
/// Obtiene la vista previa del elemento para enriquecer su fila sin repetir decodificaciones.
fn preview(file: &FoundFile) -> FilePreview {
    let Ok(info) = gio::File::for_path(&file.path).query_info(
        "standard::icon,thumbnail::path,thumbnail::is-valid",
        gio::FileQueryInfoFlags::NONE,
        None::<&gio::Cancellable>,
    ) else {
        return FilePreview::default();
    };
    FilePreview {
        thumbnail: (matches!(file.kind, FileKind::Image | FileKind::Video)
            && info.boolean("thumbnail::is-valid"))
        .then(|| {
            info.attribute_byte_string("thumbnail::path")
                .and_then(|p| decode_thumbnail(std::path::Path::new(p.as_str())))
        })
        .flatten(),
        icon: info
            .icon()
            .and_then(|i| i.to_string())
            .map(|s| s.to_string()),
    }
}

// Solo los búferes de píxeles pequeños y ya decodificados cruzan hacia el hilo de GTK. Ni el
// acceso al disco ni la decodificación de miniaturas se ejecutan al construir una fila de
// archivo.
/// Decodifica y limita una miniatura para mostrar archivos sin ampliar sus filas por imágenes
/// enormes.
fn decode_thumbnail(path: &std::path::Path) -> Option<Thumbnail> {
    let pixbuf = gtk4::gdk_pixbuf::Pixbuf::from_file_at_scale(path, 36, 36, true).ok()?;
    bounded_thumbnail(&pixbuf)
}
/// Recorta una portada de cualquier proporción a un cuadrado centrado de 36 por 36 para
/// mantener uniforme la fila del juego.
fn decode_cover(path: &std::path::Path) -> Option<Thumbnail> {
    let pixbuf = gtk4::gdk_pixbuf::Pixbuf::from_file(path).ok()?;
    let short = pixbuf.width().min(pixbuf.height()).max(1);
    let side = 36;
    let scaled = pixbuf.scale_simple(
        (pixbuf.width() * side / short).max(side),
        (pixbuf.height() * side / short).max(side),
        gtk4::gdk_pixbuf::InterpType::Bilinear,
    )?;
    let square = scaled.new_subpixbuf(
        (scaled.width() - side) / 2,
        (scaled.height() - side) / 2,
        side,
        side,
    );
    bounded_thumbnail(&square.copy()?)
}
/// Acota las dimensiones de una imagen para mantener la geometría de las filas del inventario.
fn bounded_thumbnail(pixbuf: &gtk4::gdk_pixbuf::Pixbuf) -> Option<Thumbnail> {
    let longest = pixbuf.width().max(pixbuf.height());
    let bounded = if longest > 36 {
        pixbuf.scale_simple(
            (pixbuf.width() * 36 / longest).max(1),
            (pixbuf.height() * 36 / longest).max(1),
            gtk4::gdk_pixbuf::InterpType::Bilinear,
        )?
    } else {
        pixbuf.clone()
    };
    Some(Thumbnail {
        pixels: bounded.read_pixel_bytes().to_vec().into(),
        width: bounded.width(),
        height: bounded.height(),
        stride: bounded.rowstride() as usize,
        alpha: bounded.has_alpha(),
    })
}

#[cfg(test)]
mod bench {
    use super::*;
    /// Mide cada parte del análisis completo sobre la carpeta personal real para diagnosticar
    /// su rendimiento mediante una prueba manual.
    #[test]
    #[ignore = "Reads the real home folder; run with --ignored --nocapture"]
    fn time_each_scan() {
        let cancel = AtomicBool::new(false);
        let media = std::sync::Mutex::new(MediaCache::default());
        let home = dirs::home_dir().unwrap();
        let t = std::time::Instant::now();
        let n =
            services::find_large_files(&home, DEFAULT_MINIMUM, &AtomicUsize::new(0), &cancel).len();
        eprintln!("large files walk: {:?} ({n})", t.elapsed());
        let t = std::time::Instant::now();
        let n = services::find_duplicates(
            &home,
            DEFAULT_MINIMUM,
            &services::DuplicateProgress::default(),
            &cancel,
        )
        .len();
        eprintln!("duplicates: {:?} ({n} groups)", t.elapsed());
        for kind in [Kind::LargeFiles, Kind::Apps, Kind::Models, Kind::Games] {
            let t = std::time::Instant::now();
            let _ = scan(kind, DEFAULT_MINIMUM, &cancel, &media);
            eprintln!("review {kind:?}: {:?}", t.elapsed());
        }
        let storage = Arc::new(crate::storage::Storage::new());
        for kind in [
            crate::services::clean_sources::CleanPageKind::AppCaches,
            crate::services::clean_sources::CleanPageKind::DevTools,
            crate::services::clean_sources::CleanPageKind::System,
        ] {
            let t = std::time::Instant::now();
            let n = crate::services::clean_sources::scan(
                kind,
                &storage,
                Arc::new(AtomicBool::new(false)),
            )
            .len();
            eprintln!("clean {kind:?}: {:?} ({n} rows)", t.elapsed());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Construye un objetivo temporal de prueba para comprobar los descuentos del inventario
    /// compartido.
    fn target(path: &str, size: u64) -> services::TrashTarget {
        services::TrashTarget {
            inventory: Default::default(),
            path: path.into(),
            size,
            kind: services::StorageNodeKind::Directory,
            device: 0,
            inode: 0,
        }
    }
    /// Construye un resto de aplicación de prueba para verificar actualizaciones parciales del
    /// inventario.
    fn leftover(path: &str, size: u64) -> AppLeftover {
        AppLeftover {
            key: path.into(),
            name: "leftover".into(),
            icon: None,
            status: Status::NotInstalled,
            confidence: app_leftovers::Confidence::High,
            removed_on: None,
            locations: vec![app_leftovers::Location {
                target: target(path, size),
                modified: None,
                complete: true,
            }],
        }
    }
    /// Verifica que la desinstalación y la retirada parcial de restos descuentan datos sin
    /// lanzar análisis ni indicadores de carga.
    #[test]
    fn uninstall_and_partial_leftover_removals_discount_without_jobs_or_loading() {
        let store =
            ReviewScanStore::with_job(Arc::new(|_, _, _| panic!("deletion started a scan")));
        let app = InstalledApp {
            id: "test.app".into(),
            name: "Test".into(),
            icon: None,
            bytes: 100,
            data_bytes: 50,
            removal: app_uninstall::Removal::Unavailable,
            targets: vec![],
            data_targets: vec![target("/data/app", 50)],
        };
        store.0.slots.borrow_mut()[1].inventory = Some(Inventory::Apps(Arc::new(AppInventory {
            apps: vec![app],
            leftovers: vec![leftover("/data/old", 100)],
        })));
        let notifications = Rc::new(Cell::new(0));
        let weak = store.downgrade();
        let notified = notifications.clone();
        store.subscribe(move || {
            let store = weak.upgrade().unwrap();
            assert!(!store.busy(), "discount must never set loading");
            notified.set(notified.get() + 1);
        });
        store.apply_removed(&RemovalUpdate {
            paths: ["/data/old/removed".into()].into(),
            sizes: vec![("/data/old/removed".into(), 30)],
            uninstalled: vec!["test.app".into()],
            ..Default::default()
        });
        let inventory = store.apps().unwrap();
        assert!(inventory.apps.is_empty());
        assert_eq!(
            inventory.leftover_bytes(),
            120,
            "70 failed/remaining bytes + 50 retained app data"
        );
        assert_eq!(inventory.leftovers.len(), 2);
        assert_eq!(notifications.get(), 1);
        store.forget_paths(&["/data/old".into()]);
        assert_eq!(store.apps().unwrap().leftover_bytes(), 50);
        let remaining = store.apps().unwrap();
        store.forget_paths(&["/unrelated".into()]);
        assert!(Arc::ptr_eq(&remaining, &store.apps().unwrap()));
        assert_eq!(
            notifications.get(),
            2,
            "no-op removals do not notify or re-render"
        );
        assert_eq!(
            inventory.leftover_bytes(),
            120,
            "shared old snapshots remain unchanged"
        );
    }
    /// Verifica que un inventario único se actualiza directamente y los juegos fallidos
    /// permanecen.
    #[test]
    fn unique_inventory_is_mutated_in_place_and_partial_game_failures_remain() {
        let mut inventory = Inventory::Items(Arc::new(ItemInventory {
            items: vec![ReviewItem {
                title: "Game".into(),
                source: "test".into(),
                location: "/games/main".into(),
                targets: vec![target("/games/main", 100), target("/games/shaders", 20)],
                bytes: 120,
                last_used: None,
                icon: None,
                steam: false,
            }],
            covers: HashMap::new(),
        }));
        let pointer = match &inventory {
            Inventory::Items(items) => Arc::as_ptr(items),
            _ => unreachable!(),
        };
        inventory.remove(&RemovalUpdate {
            paths: ["/games/main".into()].into(),
            ..Default::default()
        });
        let Inventory::Items(items) = inventory else {
            unreachable!()
        };
        assert_eq!(Arc::as_ptr(&items), pointer);
        assert_eq!(items.items.len(), 1);
        assert_eq!(items.bytes(), 20);
        assert_eq!(
            items.items[0].targets[0].path,
            std::path::Path::new("/games/shaders")
        );
    }
    /// Verifica que el descuento de rutas mantiene un coste acotado con inventarios grandes.
    #[test]
    fn forget_paths_performance_with_large_snapshot() {
        let store =
            ReviewScanStore::with_job(Arc::new(|_, _, _| panic!("deletion started a scan")));
        let items = (0..50_000)
            .map(|n| ReviewItem {
                title: "item".into(),
                source: "test".into(),
                location: format!("/items/{n}").into(),
                targets: vec![],
                bytes: 100,
                last_used: None,
                icon: None,
                steam: false,
            })
            .collect();
        store.0.slots.borrow_mut()[2].inventory = Some(Inventory::Items(Arc::new(ItemInventory {
            items,
            covers: HashMap::new(),
        })));
        let started = std::time::Instant::now();
        store.forget_paths(&["/items/25000".into()]);
        println!(
            "forget_paths, 50,000 items: {} us",
            started.elapsed().as_micros()
        );
        assert_eq!(store.items(Kind::Models).unwrap().items.len(), 49_999);
        assert!(!store.busy());
    }
    /// Verifica que las imágenes decodificadas se reutilizan hasta que cambian sus metadatos.
    #[test]
    fn decoded_media_is_shared_until_path_metadata_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cover");
        std::fs::write(&path, b"first").unwrap();
        let mut cache = DecodedCache::default();
        let first = cache
            .get_or_decode(&path, || Some(Thumbnail::default()))
            .unwrap();
        let second = cache
            .get_or_decode(&path, || panic!("decoded unchanged media twice"))
            .unwrap();
        assert!(Arc::ptr_eq(&first, &second));
        std::fs::write(&path, b"changed size").unwrap();
        let third = cache
            .get_or_decode(&path, || Some(Thumbnail::default()))
            .unwrap();
        assert!(!Arc::ptr_eq(&first, &third));
    }
    /// Verifica que finalizar un análisis antiguo no recupera elementos ya retirados.
    #[test]
    fn finishing_an_old_scan_does_not_resurrect_removed_items() {
        let context = glib::MainContext::new();
        context
            .with_thread_default(|| {
                context.block_on(async {
                    let (release, wait) = std::sync::mpsc::channel();
                    let wait = std::sync::Mutex::new(wait);
                    let inventory = Arc::new(ItemInventory {
                        items: vec![ReviewItem {
                            title: "item".into(),
                            source: "test".into(),
                            location: "/gone".into(),
                            targets: vec![],
                            bytes: 100,
                            last_used: None,
                            icon: None,
                            steam: false,
                        }],
                        covers: HashMap::new(),
                    });
                    let scanned = inventory.clone();
                    let calls = Arc::new(AtomicUsize::new(0));
                    let called = calls.clone();
                    let store = ReviewScanStore::with_job(Arc::new(move |_, _, _| {
                        called.fetch_add(1, Ordering::SeqCst);
                        wait.lock().unwrap().recv().unwrap();
                        Ok(Inventory::Items(scanned.clone()))
                    }));
                    store.0.slots.borrow_mut()[3].inventory = Some(Inventory::Items(inventory));
                    let (tx, rx) = async_channel::unbounded();
                    store.subscribe(move || {
                        let _ = tx.try_send(());
                    });
                    store.request(Kind::Games, true);
                    store.forget_paths(&["/gone".into()]);
                    release.send(()).unwrap();
                    while store.busy() {
                        rx.recv().await.unwrap();
                    }
                    assert_eq!(store.items(Kind::Games).unwrap().bytes(), 0);
                    assert_eq!(
                        calls.load(Ordering::SeqCst),
                        1,
                        "deletion did not schedule another scan"
                    );
                })
            })
            .unwrap();
    }

    /// Verifica que retirar rutas actualiza las instantáneas de revisión sin analizar ni
    /// alterar el inventario de aplicaciones.
    #[test]
    fn forget_paths_updates_review_snapshots_without_scanning_or_touching_apps() {
        let directory = tempfile::tempdir().unwrap();
        let removed = directory.path().join("removed");
        let similar = directory.path().join("removed-other");
        std::fs::create_dir(&removed).unwrap();
        let deleted = removed.join("nested.bin");
        let exact = directory.path().join("exact.bin");
        for path in [&deleted, &exact, &similar] {
            std::fs::write(path, [1; 10]).unwrap();
        }
        let files = services::find_large_files(
            directory.path(),
            0,
            &AtomicUsize::new(0),
            &AtomicBool::new(false),
        );
        assert_eq!(files.len(), 3);
        let large = Arc::new(LargeInventory {
            groups: vec![files.iter().map(|f| f.path.clone()).collect()],
            duplicates: files.iter().map(|file| file.path.clone()).collect(),
            previews: files
                .iter()
                .map(|file| {
                    (
                        file.path.clone(),
                        Arc::new(FilePreview {
                            icon: Some("icon".into()),
                            ..Default::default()
                        }),
                    )
                })
                .collect(),
            files,
        });
        let items = Arc::new(ItemInventory {
            items: [&removed, &deleted, &exact, &similar]
                .into_iter()
                .map(|location| ReviewItem {
                    title: "item".into(),
                    source: "source".into(),
                    location: location.clone(),
                    targets: vec![],
                    bytes: 10,
                    last_used: None,
                    icon: None,
                    steam: false,
                })
                .collect(),
            covers: [&removed, &deleted, &exact, &similar]
                .into_iter()
                .map(|path| {
                    (
                        path.clone(),
                        Arc::new(Thumbnail {
                            pixels: vec![1, 2, 3, 4].into(),
                            ..Default::default()
                        }),
                    )
                })
                .collect(),
        });
        let apps = Arc::new(AppInventory::default());
        let store = ReviewScanStore::with_job(Arc::new(|_, _, _| panic!("unexpected scan")));
        {
            let mut slots = store.0.slots.borrow_mut();
            slots[0].inventory = Some(Inventory::Large(large.clone()));
            slots[1].inventory = Some(Inventory::Apps(apps.clone()));
            slots[2].inventory = Some(Inventory::Items(items.clone()));
            slots[3].inventory = Some(Inventory::Items(items.clone()));
        }
        let notifications = Rc::new(Cell::new(0));
        let notified = notifications.clone();
        let weak = store.downgrade();
        store.subscribe(move || {
            let store = weak.upgrade().unwrap();
            assert_eq!(store.large().unwrap().files.len(), 1);
            for kind in [Kind::Models, Kind::Games] {
                assert_eq!(store.items(kind).unwrap().items.len(), 1);
            }
            notified.set(notified.get() + 1);
        });

        store.forget_paths(&[removed, deleted, exact, directory.path().join("missing")]);

        let remaining = store.large().unwrap();
        assert!(!Arc::ptr_eq(&large, &remaining));
        assert_eq!(remaining.files[0].path, similar);
        assert_eq!(remaining.bytes(), 10);
        assert!(remaining.duplicates.is_empty());
        assert_eq!(remaining.previews.len(), 1);
        assert_eq!(remaining.previews[&similar].icon.as_deref(), Some("icon"));
        for kind in [Kind::Models, Kind::Games] {
            let remaining = store.items(kind).unwrap();
            assert!(!Arc::ptr_eq(&items, &remaining));
            assert_eq!(remaining.items[0].location, similar);
            assert_eq!(remaining.bytes(), 10);
            assert_eq!(remaining.covers.len(), 1);
            assert_eq!(remaining.covers[&similar].pixels.as_ref(), [1, 2, 3, 4]);
            assert!(!store.loading(kind));
        }
        assert!(Arc::ptr_eq(&apps, &store.apps().unwrap()));
        assert_eq!(large.files.len(), 3);
        assert_eq!(large.previews.len(), 3);
        assert_eq!(large.duplicates.len(), 3);
        assert_eq!(items.items.len(), 4);
        assert_eq!(items.covers.len(), 4);
        assert_eq!(notifications.get(), 1);
        assert!(!store.busy());
    }

    /// Verifica que las miniaturas decodificadas no aumentan la altura de las filas.
    #[test]
    fn decoded_thumbnails_cannot_enlarge_file_rows() {
        let pixbuf =
            gtk4::gdk_pixbuf::Pixbuf::new(gtk4::gdk_pixbuf::Colorspace::Rgb, true, 8, 256, 128)
                .unwrap();
        pixbuf.fill(0x123456ff);
        let thumbnail = bounded_thumbnail(&pixbuf).unwrap();
        assert_eq!((thumbnail.width, thumbnail.height), (36, 18));
        assert!(thumbnail.pixels.len() <= 36 * 36 * 4);
    }
    /// Verifica que las páginas y el resumen comparten inventarios, nuevos análisis y errores.
    #[test]
    fn pages_and_overview_share_snapshots_rescans_and_failures() {
        let context = glib::MainContext::new();
        let _guard = context.acquire().unwrap();
        context
            .with_thread_default(|| {
                context.block_on(async {
                    let calls = Arc::new(AtomicUsize::new(0));
                    let counted = calls.clone();
                    let store = ReviewScanStore::with_job(Arc::new(move |kind, minimum, _| {
                        counted.fetch_add(1, Ordering::SeqCst);
                        if minimum == 42 {
                            return Err("scan failed".into());
                        }
                        Ok(match kind {
                            Kind::LargeFiles => {
                                Inventory::Large(Arc::new(LargeInventory::default()))
                            }
                            Kind::Apps => Inventory::Apps(Arc::new(AppInventory::default())),
                            Kind::Models | Kind::Games => Inventory::Items(Arc::default()),
                        })
                    }));
                    let (tx, rx) = async_channel::unbounded();
                    let weak = store.downgrade();
                    store.subscribe(move || {
                        let s = weak.upgrade().unwrap();
                        if !s.busy() {
                            tx.try_send(()).unwrap();
                        }
                    });
                    store.request_all(false);
                    while store.busy() {
                        rx.recv().await.unwrap();
                    }
                    let large = store.large().unwrap();
                    let apps = store.apps().unwrap();
                    store.request_all(false);
                    assert_eq!(calls.load(Ordering::SeqCst), 4);
                    assert!(Arc::ptr_eq(&large, &store.large().unwrap()));
                    assert!(Arc::ptr_eq(&apps, &store.apps().unwrap()));
                    store.request(Kind::Apps, true);
                    rx.recv().await.unwrap();
                    assert!(!Arc::ptr_eq(&apps, &store.apps().unwrap()));
                    assert!(Arc::ptr_eq(&large, &store.large().unwrap()));
                    store.request_large(42, true);
                    rx.recv().await.unwrap();
                    assert_eq!(
                        store.error(Kind::LargeFiles).as_deref(),
                        Some("scan failed")
                    );
                    assert!(Arc::ptr_eq(&large, &store.large().unwrap()));
                    assert_eq!(calls.load(Ordering::SeqCst), 6);
                })
            })
            .unwrap();
    }

    #[test]
    fn preferred_folder_preserves_one_copy_even_outside_the_filter() {
        let inventory = LargeInventory {
            groups: vec![
                vec!["/a/1".into(), "/b/1".into()],
                vec!["/a/2".into(), "/c/2".into()],
            ],
            ..Default::default()
        };
        assert_eq!(
            inventory.unprotected_copies(&inventory.keep_copies()).len(),
            4
        );
        assert_eq!(
            inventory.preferred_copies(Some(std::path::Path::new("/b"))),
            HashSet::from([PathBuf::from("/b/1"), PathBuf::from("/a/2")])
        );
    }

    #[test]
    fn changed_keeper_blocks_only_its_duplicate_group() {
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in [("a", "111"), ("b", "111"), ("c", "222"), ("d", "222")] {
            std::fs::write(dir.path().join(name), body).unwrap();
        }
        let (files, groups) =
            services::scan_large(dir.path(), 1, &Default::default(), &AtomicBool::new(false));
        let inv = LargeInventory {
            files,
            groups: groups
                .into_iter()
                .map(|g| g.files.into_iter().map(|f| f.path).collect())
                .collect(),
            ..Default::default()
        };
        let keep = inv.keep_copies();
        assert_eq!(keep.len(), 2);
        assert!(inv.unprotected_copies(&keep).is_empty());
        std::fs::write(&inv.groups[0][0], "modified").unwrap();
        assert_eq!(
            inv.unprotected_copies(&keep),
            inv.groups[0].iter().cloned().collect()
        );
    }

    #[test]
    fn duplicate_groups_keep_one_path_and_disappear_at_one() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("second-volume");
        std::fs::create_dir(&root).unwrap();
        for (name, content) in [
            ("a", "one"),
            ("b", "one"),
            ("c", "two"),
            ("d", "two"),
            ("e", "two"),
        ] {
            std::fs::write(root.join(name), content).unwrap();
        }
        let (files, groups) =
            services::scan_large(&root, 1, &Default::default(), &AtomicBool::new(false));
        assert!(files.iter().all(|f| f.root == root));
        let groups: Vec<Vec<PathBuf>> = groups
            .into_iter()
            .map(|g| g.files.into_iter().map(|f| f.path).collect())
            .collect();
        let mut inv = Inventory::Large(Arc::new(LargeInventory {
            files,
            duplicates: groups.iter().flatten().cloned().collect(),
            groups,
            ..Default::default()
        }));
        let Inventory::Large(s) = &inv else {
            unreachable!()
        };
        let keep = s.keep_copies();
        assert_eq!(keep.len(), 2);
        assert!(s
            .groups
            .iter()
            .all(|g| g.iter().filter(|p| keep.contains(*p)).count() == 1));
        let paths = s.duplicates.difference(&keep).cloned().collect();
        inv.remove(&RemovalUpdate {
            paths,
            ..Default::default()
        });
        let Inventory::Large(s) = inv else {
            unreachable!()
        };
        assert_eq!(s.files.len(), 2);
        assert!(s.duplicates.is_empty());
        let file = &s.files[0];
        let result = services::remove_with_progress(
            &file.root,
            &[file.trash_target()],
            crate::models::RemovalMethod::Permanent,
            None,
        );
        assert_eq!(result.moved.len(), 1);
    }
}
