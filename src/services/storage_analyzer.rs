use gio::prelude::*;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::SystemTime;
use thiserror::Error;
use walkdir::WalkDir;

use crate::models::RemovalMethod;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageNodeKind {
    File,
    Directory,
}

#[derive(Debug, Clone)]
pub struct StorageNode {
    pub path: PathBuf,
    pub kind: StorageNodeKind,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub device: u64,
    pub inode: u64,
    pub children: Vec<StorageNode>,
}

impl StorageNode {
    /// Proporciona el nombre legible del elemento para mostrarlo en la interfaz.
    pub fn display_name(&self) -> String {
        self.path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    /// Consulta el tipo de nodo para distinguir la navegación de carpetas de los archivos
    /// individuales.
    pub fn is_directory(&self) -> bool {
        self.kind == StorageNodeKind::Directory
    }

    /// Localiza un nodo por su ruta para navegar o actualizar una parte del árbol analizado.
    pub fn find(&self, path: &Path) -> Option<&StorageNode> {
        if self.path == path {
            return Some(self);
        }
        if !path.starts_with(&self.path) {
            return None;
        }
        self.children.iter().find_map(|child| child.find(path))
    }
}

/// Identidad y longitud lógica para validar, bloques asignados para descontar.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Stamp {
    dev: u64,
    ino: u64,
    kind: u32,
    length: u64,
    modified: Option<SystemTime>,
    allocated: u64,
}
impl Stamp {
    pub(crate) fn new(m: &fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            kind: m.mode() & libc::S_IFMT,
            length: m.len(),
            modified: m.modified().ok(),
            allocated: allocated_size(m),
        }
    }
    fn matches(&self, m: &fs::Metadata) -> bool {
        self.dev == m.dev()
            && self.ino == m.ino()
            && self.kind == m.mode() & libc::S_IFMT
            && (m.is_dir() || (self.length == m.len() && self.modified == m.modified().ok()))
    }
}
pub(crate) type Inventory = std::collections::BTreeMap<PathBuf, Stamp>;

#[derive(Debug, Clone)]
pub struct StorageAnalysis {
    pub(crate) inventory: Arc<Inventory>,
    pub root: StorageNode,
    pub files_scanned: usize,
    pub directories_scanned: usize,
    pub skipped: Vec<String>,
}

impl StorageAnalysis {
    /// Obtiene el total de elementos del nodo para presentar el alcance de la selección.
    pub fn item_count(&self) -> usize {
        self.files_scanned + self.directories_scanned
    }

    /// Descuenta eliminaciones confirmadas, incluidos archivos ocultos por los límites de
    /// tamaño o de hijos, para mantener correctos los totales del árbol.
    pub fn apply_removed(&mut self, update: &super::removal_update::RemovalUpdate) -> bool {
        if update.removes(&self.root.path) {
            self.inventory = Default::default();
            self.root.children.clear();
            self.root.size = 0;
            self.files_scanned = 0;
            self.directories_scanned = 1;
            return true;
        }
        // Agrupa los descuentos por ancestro. Una segunda notificación ya no
        // encuentra la ruta en el inventario, aunque estuviera oculta por el filtro.
        let mut discounts: HashMap<PathBuf, u64> = HashMap::new();
        let inventory = Arc::make_mut(&mut self.inventory);
        let mut removed = HashSet::new();
        for path in update
            .paths
            .iter()
            .filter(|p| p.starts_with(&self.root.path))
        {
            if !inventory.contains_key(path) {
                continue;
            }
            let paths: Vec<_> = inventory
                .range(path.clone()..)
                .take_while(|(p, _)| p.starts_with(path))
                .map(|(p, _)| p.clone())
                .collect();
            for p in paths {
                let Some(stamp) = inventory.remove(&p) else {
                    continue;
                };
                if stamp.kind == libc::S_IFDIR {
                    self.directories_scanned = self.directories_scanned.saturating_sub(1);
                } else {
                    self.files_scanned = self.files_scanned.saturating_sub(1);
                }
                for parent in p
                    .ancestors()
                    .skip(1)
                    .take_while(|a| a.starts_with(&self.root.path))
                {
                    *discounts.entry(parent.to_owned()).or_default() += stamp.allocated;
                }
                removed.insert(p);
            }
        }
        // Algunos sistemas de archivos cambian la asignación del directorio al
        // retirar hijos. Actualiza ese coste únicamente para los ancestros afectados.
        let mut growth = HashMap::<PathBuf, u64>::new();
        for path in discounts.keys().cloned().collect::<Vec<_>>() {
            let Some(stamp) = inventory.get_mut(&path) else {
                continue;
            };
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !stamp.matches(&meta) {
                continue;
            }
            let new = allocated_size(&meta);
            if new == stamp.allocated {
                continue;
            }
            for ancestor in path
                .ancestors()
                .take_while(|a| a.starts_with(&self.root.path))
            {
                *discounts.entry(ancestor.to_owned()).or_default() +=
                    stamp.allocated.saturating_sub(new);
                *growth.entry(ancestor.to_owned()).or_default() +=
                    new.saturating_sub(stamp.allocated);
            }
            stamp.allocated = new;
        }
        fn apply(
            growth: &HashMap<PathBuf, u64>,
            node: &mut StorageNode,
            removed: &HashSet<PathBuf>,
            discounts: &HashMap<PathBuf, u64>,
        ) {
            let Some(bytes) = discounts.get(&node.path) else {
                return;
            };
            node.size = node
                .size
                .saturating_sub(*bytes)
                .saturating_add(growth.get(&node.path).copied().unwrap_or(0));
            node.children.retain_mut(|child| {
                if removed.contains(&child.path) {
                    return false;
                }
                apply(growth, child, removed, discounts);
                true
            });
        }
        apply(&growth, &mut self.root, &removed, &discounts);
        !removed.is_empty()
    }

    #[cfg(test)]
    /// Retira varias rutas del árbol sin contabilizar dos veces descendientes ya cubiertos.
    pub fn remove_paths(&mut self, removed: &[PathBuf]) {
        /// Retira una ruta y ajusta sus ancestros para mantener consistentes los totales del
        /// árbol.
        fn remove(node: &mut StorageNode, path: &Path) -> Option<StorageNode> {
            if !path.starts_with(&node.path) {
                return None;
            }
            let index = node
                .children
                .iter()
                .position(|child| path.starts_with(&child.path))?;
            let removed = if node.children[index].path == path {
                node.children.remove(index)
            } else {
                remove(&mut node.children[index], path)?
            };
            node.size = node.size.saturating_sub(removed.size);
            Some(removed)
        }

        /// Obtiene los recuentos del nodo para actualizar los resúmenes de archivos y carpetas.
        fn counts(node: &StorageNode) -> (usize, usize) {
            node.children.iter().fold(
                match node.kind {
                    StorageNodeKind::File => (1, 0),
                    StorageNodeKind::Directory => (0, 1),
                },
                |(files, directories), child| {
                    let (child_files, child_directories) = counts(child);
                    (files + child_files, directories + child_directories)
                },
            )
        }

        // La raíz del análisis queda protegida por la validación de papelera y se mantiene como
        // ancla.
        for path in removed {
            if let Some(node) = remove(&mut self.root, path) {
                let (files, directories) = counts(&node);
                self.files_scanned = self.files_scanned.saturating_sub(files);
                self.directories_scanned = self.directories_scanned.saturating_sub(directories);
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StorageScanOptions {
    pub minimum_size: u64,
    pub stay_on_filesystem: bool,
    pub max_children_per_directory: usize,
}

impl Default for StorageScanOptions {
    /// Construye los valores iniciales de este tipo para disponer de una configuración de
    /// referencia en el análisis de almacenamiento.
    fn default() -> Self {
        Self {
            minimum_size: 100 * 1024 * 1024,
            stay_on_filesystem: true,
            max_children_per_directory: 500,
        }
    }
}

#[derive(Debug, Error)]
pub enum StorageAnalysisError {
    #[error("The storage scan was cancelled")]
    Cancelled,
    #[error("The selected location is not a local directory: {0}")]
    InvalidRoot(PathBuf),
    #[error("Could not inspect {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Default)]
struct DirectoryAccumulator {
    size: u64,
    children: Vec<StorageNode>,
}

impl DirectoryAccumulator {
    /// Conserva los hijos necesarios según el límite para acotar la memoria del análisis.
    fn retain_child(&mut self, child: StorageNode, limit: usize) {
        self.children.push(child);
        // Compacta por lotes para que los directorios anchos usen O(límite) huecos de candidatos.
        if self.children.len() >= limit.saturating_mul(2) {
            self.rank_children(limit);
        }
    }

    /// Ordena y limita los hijos visibles sin perder los totales para mostrar los elementos más
    /// relevantes.
    fn rank_children(&mut self, limit: usize) {
        // El orden estable conserva el orden de recorrido entre entradas de tamaño igual.
        self.children.sort_by_key(|child| Reverse(child.size));
        self.children.truncate(limit);
    }
}

/// Recorre el almacenamiento con límites, filtros y cancelación para construir el árbol de uso
/// de disco.
pub fn analyze_storage(
    root: &Path,
    options: StorageScanOptions,
    cancelled: Arc<AtomicBool>,
) -> Result<StorageAnalysis, StorageAnalysisError> {
    let root = fs::canonicalize(root).map_err(|source| StorageAnalysisError::Io {
        path: root.to_path_buf(),
        source,
    })?;
    let root_metadata = fs::symlink_metadata(&root).map_err(|source| StorageAnalysisError::Io {
        path: root.clone(),
        source,
    })?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err(StorageAnalysisError::InvalidRoot(root));
    }

    let mut accumulators: HashMap<PathBuf, DirectoryAccumulator> = HashMap::new();
    let mut hard_links: HashSet<(u64, u64)> = HashSet::new();
    let mut skipped = Vec::new();
    let mut files_scanned = 0usize;
    let mut directories_scanned = 0usize;
    let mut root_node = None;
    let mut inventory = Inventory::new();

    let child_limit = options.max_children_per_directory.max(1);
    let walker = WalkDir::new(&root)
        .follow_links(false)
        .same_file_system(options.stay_on_filesystem)
        .contents_first(true)
        .max_open(32)
        .into_iter()
        // Con un disco elegido no se entra a carpetas de otros discos.
        .filter_entry(|entry| {
            entry.depth() == 0
                || !entry.file_type().is_dir()
                || super::disk_scope::may_contain(entry.path())
        });

    for entry in walker {
        if cancelled.load(Ordering::Relaxed) {
            return Err(StorageAnalysisError::Cancelled);
        }

        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                if skipped.len() < 100 {
                    skipped.push(error.to_string());
                }
                continue;
            }
        };
        let path = entry.path();
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) => {
                if skipped.len() < 100 {
                    skipped.push(format!("{}: {error}", path.display()));
                }
                continue;
            }
        };

        if metadata.file_type().is_symlink()
            || (options.stay_on_filesystem && metadata.dev() != root_metadata.dev())
        {
            continue;
        }

        if metadata.is_file() {
            if !super::disk_scope::includes(path) {
                continue;
            }
            let identity = (metadata.dev(), metadata.ino());
            if metadata.nlink() > 1 && !hard_links.insert(identity) {
                continue;
            }

            inventory.insert(path.to_owned(), Stamp::new(&metadata));
            files_scanned += 1;
            let size = allocated_size(&metadata);
            let Some(parent) = path.parent() else {
                continue;
            };
            let accumulator = accumulators.entry(parent.to_path_buf()).or_default();
            accumulator.size = accumulator.size.saturating_add(size);
            if size >= options.minimum_size {
                accumulator.retain_child(
                    StorageNode {
                        path: path.to_path_buf(),
                        kind: StorageNodeKind::File,
                        size,
                        modified: metadata.modified().ok(),
                        device: metadata.dev(),
                        inode: metadata.ino(),
                        children: Vec::new(),
                    },
                    child_limit,
                );
            }
            continue;
        }

        if !metadata.is_dir() {
            continue;
        }

        inventory.insert(path.to_owned(), Stamp::new(&metadata));
        directories_scanned += 1;
        let mut accumulator = accumulators.remove(path).unwrap_or_default();
        accumulator.size = accumulator.size.saturating_add(allocated_size(&metadata));
        accumulator.rank_children(child_limit);

        let node = StorageNode {
            path: path.to_path_buf(),
            kind: StorageNodeKind::Directory,
            size: accumulator.size,
            modified: metadata.modified().ok(),
            device: metadata.dev(),
            inode: metadata.ino(),
            children: accumulator.children,
        };

        if path == root {
            root_node = Some(node);
            continue;
        }

        let Some(parent) = path.parent() else {
            continue;
        };
        let parent_accumulator = accumulators.entry(parent.to_path_buf()).or_default();
        parent_accumulator.size = parent_accumulator.size.saturating_add(node.size);
        if node.size >= options.minimum_size {
            parent_accumulator.retain_child(node, child_limit);
        }
    }

    let root = root_node.ok_or_else(|| StorageAnalysisError::InvalidRoot(root.clone()))?;
    Ok(StorageAnalysis {
        inventory: Arc::new(inventory),
        root,
        files_scanned,
        directories_scanned,
        skipped,
    })
}

/// Obtiene el espacio asignado al archivo para reflejar su ocupación real en disco.
fn allocated_size(metadata: &fs::Metadata) -> u64 {
    let allocated = metadata.blocks().saturating_mul(512);
    if allocated > 0 {
        allocated
    } else {
        metadata.len()
    }
}

#[derive(Debug, Clone)]
pub struct TrashTarget {
    pub(crate) inventory: Arc<Inventory>,
    pub path: PathBuf,
    pub kind: StorageNodeKind,
    pub size: u64,
    pub device: u64,
    pub inode: u64,
}

impl TrashTarget {
    pub(crate) fn from_scan(node: &StorageNode, inventory: Arc<Inventory>) -> Self {
        Self {
            inventory,
            path: node.path.clone(),
            kind: node.kind,
            size: node.size,
            device: node.device,
            inode: node.inode,
        }
    }
}

#[derive(Debug, Default)]
pub struct TrashResult {
    pub moved: Vec<(PathBuf, u64)>,
    pub failed: Vec<(PathBuf, String)>,
    /// Bytes de `moved` que se borraron sin pasar por la papelera.
    pub deleted_bytes: u64,
    /// Objetivos que no cupieron en la papelera porque el disco está lleno, con la carpeta
    /// raíz con la que se revalidan. No aparecen en `failed`: se pueden reintentar sin papelera.
    pub no_space: Vec<(PathBuf, TrashTarget)>,
}

impl TrashResult {
    /// Suma los bytes movidos correctamente para distinguirlos de los objetivos fallidos.
    pub fn bytes_moved(&self) -> u64 {
        self.moved.iter().map(|(_, size)| *size).sum()
    }

    /// Bytes que siguen ocupando espacio en la papelera.
    pub fn bytes_trashed(&self) -> u64 {
        self.bytes_moved().saturating_sub(self.deleted_bytes)
    }

    /// Une el resultado de otra operación para informar de todo junto.
    pub fn merge(&mut self, other: Self) {
        self.moved.extend(other.moved);
        self.failed.extend(other.failed);
        self.deleted_bytes += other.deleted_bytes;
        self.no_space.extend(other.no_space);
    }

    /// Pasa los objetivos sin espacio en la papelera a fallidos, para cuando el usuario no
    /// autoriza borrarlos sin papelera.
    pub fn give_up_no_space(&mut self) {
        for (_, target) in self.no_space.drain(..) {
            self.failed.push((
                target.path,
                crate::i18n::tr("Not enough disk space to move it to Trash"),
            ));
        }
    }
}

/// Revalida los objetivos y los retira con la forma de borrar elegida en la configuración,
/// informando del avance y de los errores individuales. Si la papelera no tiene espacio, deja
/// el objetivo en `no_space` para que el usuario decida si se borra sin papelera.
pub fn remove_with_progress(
    scan_root: &Path,
    targets: &[TrashTarget],
    method: RemovalMethod,
    progress: Option<&super::CleanProgress>,
) -> TrashResult {
    let mut result = TrashResult::default();
    let targets = normalize_targets(targets);
    if crate::services::simulation::active() {
        return super::simulation::remove(targets, method, progress);
    }
    let idle = AtomicBool::new(false);
    let cancelled = progress.map_or(&idle, |p| p.cancelled.as_ref());
    let open = super::open_files::open_file_ids();

    for target in targets {
        if cancelled.load(Ordering::Relaxed) {
            result
                .failed
                .push((target.path, crate::i18n::tr("Cleaning cancelled.")));
            break;
        }
        if let Err(reason) = validate_trash_target(scan_root, &target) {
            result.failed.push((target.path.clone(), reason));
            continue;
        }

        let entries = match verified_entries(&target, &open, cancelled) {
            Ok(entries) => entries,
            Err(e) => {
                result.failed.push((target.path, e));
                continue;
            }
        };
        if cancelled.load(Ordering::Relaxed) {
            result
                .failed
                .push((target.path, crate::i18n::tr("Cleaning cancelled.")));
            break;
        }
        let removed = match method {
            RemovalMethod::Trash => {
                match gio::File::for_path(&target.path).trash(None::<&gio::Cancellable>) {
                    Ok(()) => Ok(()),
                    Err(error) if error.matches(gio::IOErrorEnum::NoSpace) => {
                        result.no_space.push((scan_root.to_path_buf(), target));
                        continue;
                    }
                    Err(error) => Err(error.to_string()),
                }
            }
            RemovalMethod::Permanent | RemovalMethod::Secure => {
                delete_target(
                    &target,
                    entries,
                    method == RemovalMethod::Secure,
                    cancelled,
                    &mut result,
                    progress,
                );
                continue;
            }
        };
        match removed {
            Ok(()) => {
                if let Some(progress) = progress {
                    progress
                        .bytes_done
                        .fetch_add(target.size, Ordering::Relaxed);
                    progress.files_done.fetch_add(1, Ordering::Relaxed);
                }

                result.moved.push((target.path, target.size));
            }
            Err(error) => result.failed.push((target.path, error)),
        }
    }

    if cancelled.load(Ordering::Relaxed) {
        result.give_up_no_space();
    }
    result
}

/// Comprueba todos los hijos, incluidos los que no cabían en la vista.
fn verified_entries(
    target: &TrashTarget,
    open: &HashSet<(u64, u64)>,
    cancel: &AtomicBool,
) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    let changed = || "The selected item changed after the scan; scan again first".to_string();
    for entry in WalkDir::new(&target.path)
        .follow_root_links(false)
        .follow_links(false)
        .same_file_system(true)
        .contents_first(true)
    {
        if cancel.load(Ordering::Relaxed) {
            return Err(crate::i18n::tr("Cleaning cancelled."));
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let m = entry.metadata().map_err(|e| e.to_string())?;
        if m.dev() != target.device
            || m.uid() != unsafe { libc::getuid() }
            || !(m.is_file() || m.is_dir() || m.is_symlink())
            || !target
                .inventory
                .get(entry.path())
                .is_some_and(|stamp| stamp.matches(&m))
        {
            return Err(changed());
        }
        if open.contains(&(m.dev(), m.ino())) {
            return Err(format!("In use: {}", entry.path().display()));
        }
        paths.push(entry.into_path());
    }
    if paths.len()
        != target
            .inventory
            .range(target.path.clone()..)
            .take_while(|(p, _)| p.starts_with(&target.path))
            .count()
    {
        return Err(changed());
    }
    Ok(paths)
}

/// Si una retirada falla, publica únicamente los hijos que sí se eliminaron.
fn delete_target(
    target: &TrashTarget,
    entries: Vec<PathBuf>,
    secure: bool,
    cancel: &AtomicBool,
    result: &mut TrashResult,
    progress: Option<&super::CleanProgress>,
) {
    let mut done = Vec::new();
    let mut partial = 0;
    for path in entries {
        let remove = || -> std::io::Result<()> {
            if cancel.load(Ordering::Relaxed) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "Cancelled",
                ));
            }
            let m = fs::symlink_metadata(&path)?;
            if !target.inventory[&path].matches(&m) {
                return Err(std::io::Error::other("Changed after scan"));
            }
            if m.is_dir() {
                fs::remove_dir(&path)
            } else if secure && m.is_file() {
                super::secure_delete::secure_delete_file(&path, &m, cancel).map(|_| ())
            } else {
                fs::remove_file(&path)
            }
        };
        if let Err(error) = remove() {
            result.failed.push((path, error.to_string()));
            result.moved.extend(done);
            result.deleted_bytes += partial;
            return;
        }
        let size = target.inventory[&path].allocated.min(target.size - partial);
        partial += size;
        if let Some(p) = progress {
            p.bytes_done.fetch_add(size, Ordering::Relaxed);
        }
        done.push((path, size));
    }
    if let Some(p) = progress {
        p.bytes_done
            .fetch_add(target.size - partial, Ordering::Relaxed);
        p.files_done.fetch_add(1, Ordering::Relaxed);
    }
    result.deleted_bytes += target.size;
    result.moved.push((target.path.clone(), target.size));
}

/// Elimina rutas repetidas y descendientes de carpetas seleccionadas para no procesar el mismo
/// contenido dos veces.
fn normalize_targets(targets: &[TrashTarget]) -> Vec<TrashTarget> {
    let mut sorted: Vec<_> = targets.iter().collect();
    sorted.sort_by_cached_key(|target| (target.path.components().count(), target.path.as_path()));
    sorted.dedup_by(|a, b| a.path == b.path);

    let mut directories = HashSet::new();
    let mut normalized = Vec::new();
    for target in sorted {
        if target
            .path
            .ancestors()
            .skip(1)
            .any(|p| directories.contains(p))
        {
            continue;
        }
        if target.kind == StorageNodeKind::Directory {
            directories.insert(target.path.as_path());
        }
        normalized.push(target.clone());
    }
    normalized
}

/// Comprueba identidad y límites del objetivo para rechazar la raíz analizada y elementos
/// sustituidos.
fn validate_trash_target(scan_root: &Path, target: &TrashTarget) -> Result<(), String> {
    if target.path == scan_root || !target.path.starts_with(scan_root) {
        return Err("The scan root itself and paths outside it are protected".to_string());
    }
    if target.path == Path::new("/") {
        return Err("The filesystem root is protected".to_string());
    }
    if let Some(home) = dirs::home_dir() {
        if target.path == home || home.starts_with(&target.path) {
            return Err("The home directory and its ancestors are protected".to_string());
        }
    }

    let canonical_root = fs::canonicalize(scan_root)
        .map_err(|error| format!("Could not re-check the analyzed folder: {error}"))?;
    if canonical_root != scan_root {
        return Err("The analyzed folder changed after the scan; scan again first".to_string());
    }

    let canonical_target = fs::canonicalize(&target.path)
        .map_err(|error| format!("Could not re-check the selected item: {error}"))?;
    if canonical_target != target.path || !canonical_target.starts_with(&canonical_root) {
        return Err("The selected path changed after the scan; scan again first".to_string());
    }

    let metadata = fs::symlink_metadata(&target.path)
        .map_err(|error| format!("Could not re-check the selected item: {error}"))?;
    if metadata.file_type().is_symlink() {
        return Err("Symbolic links cannot be moved by the analyzer".to_string());
    }
    if metadata.uid() != unsafe { libc::getuid() } {
        return Err("The selected item is not owned by the current user".to_string());
    }
    if metadata.dev() != target.device || metadata.ino() != target.inode {
        return Err("The selected item changed after the scan; scan again first".to_string());
    }
    if metadata.is_dir() != (target.kind == StorageNodeKind::Directory) {
        return Err("The selected item type changed after the scan".to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Prepara un árbol de ejemplo para comprobar el descuento de eliminaciones en las pruebas.
    fn removal_analysis() -> StorageAnalysis {
        /// Construye un nodo de prueba para reproducir jerarquías de almacenamiento de forma
        /// aislada.
        fn node(path: &str, size: u64, children: Option<Vec<StorageNode>>) -> StorageNode {
            StorageNode {
                path: path.into(),
                kind: if children.is_some() {
                    StorageNodeKind::Directory
                } else {
                    StorageNodeKind::File
                },
                size,
                modified: None,
                device: 1,
                inode: 1,
                children: children.unwrap_or_default(),
            }
        }
        StorageAnalysis {
            inventory: Default::default(),
            root: node(
                "/scan",
                200,
                Some(vec![
                    node(
                        "/scan/a",
                        140,
                        Some(vec![node(
                            "/scan/a/b",
                            110,
                            Some(vec![
                                node("/scan/a/b/one", 60, None),
                                node("/scan/a/b/two", 30, None),
                            ]),
                        )]),
                    ),
                    node("/scan/keep", 40, None),
                ]),
            ),
            files_scanned: 3,
            directories_scanned: 3,
            skipped: vec![],
        }
    }

    /// Verifica que las retiradas externas descuentan archivos ocultos sin duplicar el tamaño
    /// de directorios.
    #[test]
    fn external_removals_discount_hidden_files_without_double_counting_directories() {
        let mut analysis = removal_analysis();
        let original = analysis.root.size;
        analysis.root.size += 10;
        for (path, kind, size) in [
            ("/scan/hidden", libc::S_IFREG, 10),
            ("/scan/a/b", libc::S_IFDIR, 50),
            ("/scan/a/b/one", libc::S_IFREG, 60),
        ] {
            Arc::make_mut(&mut analysis.inventory).insert(
                path.into(),
                Stamp {
                    dev: 1,
                    ino: 1,
                    kind,
                    length: 0,
                    modified: None,
                    allocated: size,
                },
            );
        }
        let update = super::super::removal_update::RemovalUpdate {
            paths: [
                "/scan/hidden".into(),
                "/scan/a/b".into(),
                "/scan/a/b/one".into(),
            ]
            .into(),
            sizes: vec![("/scan/hidden".into(), 10), ("/scan/a/b/one".into(), 60)],
            ..Default::default()
        };
        assert!(analysis.apply_removed(&update));
        assert_eq!(analysis.root.size, original - 110);
        assert!(analysis.root.find(Path::new("/scan/a/b")).is_none());
        assert!(!analysis.apply_removed(&super::super::removal_update::RemovalUpdate::default()));
    }

    /// Verifica que retirar un archivo ajusta los tamaños y recuentos de todos sus ancestros.
    #[test]
    fn remove_file_updates_every_ancestor_and_counts() {
        let mut analysis = removal_analysis();
        analysis.remove_paths(&["/scan/a/b/one".into()]);
        assert!(analysis.root.find(Path::new("/scan/a/b/one")).is_none());
        assert_eq!(analysis.root.size, 140);
        assert_eq!(analysis.root.find(Path::new("/scan/a")).unwrap().size, 80);
        assert_eq!(analysis.root.find(Path::new("/scan/a/b")).unwrap().size, 50);
        assert_eq!(
            analysis.root.find(Path::new("/scan/keep")).unwrap().size,
            40
        );
        assert_eq!(
            (analysis.files_scanned, analysis.directories_scanned),
            (2, 3)
        );
    }

    /// Verifica que retirar un directorio descuenta su tamaño completo y sus descendientes.
    #[test]
    fn remove_directory_uses_its_total_size_and_counts_descendants() {
        let mut analysis = removal_analysis();
        analysis.remove_paths(&["/scan/a/b".into()]);
        assert!(analysis.root.find(Path::new("/scan/a/b")).is_none());
        assert_eq!(analysis.root.size, 90);
        assert_eq!(analysis.root.find(Path::new("/scan/a")).unwrap().size, 30);
        assert_eq!(
            analysis.root.find(Path::new("/scan/keep")).unwrap().size,
            40
        );
        assert_eq!(
            (analysis.files_scanned, analysis.directories_scanned),
            (1, 2)
        );
    }

    /// Verifica que las rutas repetidas y anidadas solo se descuentan una vez.
    #[test]
    fn remove_nested_and_repeated_paths_only_subtracts_once() {
        for paths in [
            vec!["/scan/a", "/scan/a/b", "/scan/a/b/one", "/scan/a"],
            vec!["/scan/a/b/one", "/scan/a/b", "/scan/a", "/scan/a"],
        ] {
            let mut analysis = removal_analysis();
            analysis.remove_paths(&paths.into_iter().map(PathBuf::from).collect::<Vec<_>>());
            assert!(analysis.root.find(Path::new("/scan/a")).is_none());
            assert_eq!(analysis.root.size, 60);
            assert_eq!(analysis.root.children.len(), 1);
            assert_eq!(
                (analysis.files_scanned, analysis.directories_scanned),
                (1, 1)
            );
        }
    }

    /// Verifica que retirar rutas ausentes no altera los tamaños ni los recuentos.
    #[test]
    fn remove_missing_paths_preserves_sizes_and_counts() {
        let mut analysis = removal_analysis();
        analysis.remove_paths(&[
            "/scan/a/b/missing".into(),
            "/scan/a-old".into(),
            "/outside".into(),
        ]);
        analysis.remove_paths(&[]);
        assert_eq!(analysis.root.size, 200);
        assert_eq!(analysis.root.find(Path::new("/scan/a")).unwrap().size, 140);
        assert_eq!(
            analysis.root.find(Path::new("/scan/a/b")).unwrap().size,
            110
        );
        assert_eq!(
            (analysis.files_scanned, analysis.directories_scanned),
            (3, 3)
        );
    }

    /// Verifica que los descuentos no producen desbordamientos en tamaños ni recuentos.
    #[test]
    fn removal_saturates_sizes_and_counts() {
        let mut analysis = removal_analysis();
        analysis.root.size = 1;
        analysis.files_scanned = 0;
        analysis.directories_scanned = 0;
        analysis.remove_paths(&["/scan/a".into()]);
        assert_eq!(analysis.root.size, 0);
        assert_eq!(
            (analysis.files_scanned, analysis.directories_scanned),
            (0, 0)
        );
    }

    /// Verifica que limitar los hijos visibles conserva los totales y un orden estable.
    #[test]
    fn child_limit_preserves_totals_and_stable_order() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..29 {
            fs::write(dir.path().join(i.to_string()), vec![0; (i % 4) * 8192]).unwrap();
        }
        let scan = |limit| {
            analyze_storage(
                dir.path(),
                StorageScanOptions {
                    minimum_size: 0,
                    max_children_per_directory: limit,
                    ..Default::default()
                },
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap()
        };
        let full = scan(usize::MAX);
        for limit in [0usize, 1, 5] {
            let capped = scan(limit);
            assert_eq!(capped.root.size, full.root.size);
            assert_eq!(capped.files_scanned, 29);
            assert!(capped.root.children.iter().map(|n| &n.path).eq(full
                .root
                .children
                .iter()
                .take(limit.max(1))
                .map(|n| &n.path)));
        }
    }

    /// Verifica que el análisis acumula tamaños de carpetas y aplica el umbral de archivos.
    #[test]
    fn scan_aggregates_directories_and_filters_small_files() {
        let directory = tempfile::tempdir().unwrap();
        let nested = directory.path().join("nested");
        fs::create_dir(&nested).unwrap();
        let large = nested.join("large.bin");
        let small = nested.join("small.bin");
        fs::File::create(&large)
            .unwrap()
            .write_all(&vec![0_u8; 16 * 1024])
            .unwrap();
        fs::write(&small, b"small").unwrap();

        let analysis = analyze_storage(
            directory.path(),
            StorageScanOptions {
                minimum_size: 8 * 1024,
                ..Default::default()
            },
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

        let nested_node = analysis.root.find(&nested).unwrap();
        assert!(nested_node.size >= 16 * 1024);
        assert!(nested_node.find(&large).is_some());
        assert!(nested_node.find(&small).is_none());
        assert_eq!(analysis.files_scanned, 2);
    }

    /// Verifica que el análisis omite enlaces simbólicos y no duplica enlaces duros.
    #[test]
    fn scan_ignores_symlinks_and_duplicate_hard_links() {
        let directory = tempfile::tempdir().unwrap();
        let original = directory.path().join("original.bin");
        let hard_link = directory.path().join("hard-link.bin");
        let symlink = directory.path().join("symlink.bin");
        fs::write(&original, vec![1_u8; 8192]).unwrap();
        fs::hard_link(&original, &hard_link).unwrap();
        std::os::unix::fs::symlink(&original, &symlink).unwrap();

        let analysis = analyze_storage(
            directory.path(),
            StorageScanOptions {
                minimum_size: 1,
                ..Default::default()
            },
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

        assert_eq!(analysis.files_scanned, 1);
        assert_eq!(analysis.root.children.len(), 1);
        assert!(
            analysis.root.children[0].path == original
                || analysis.root.children[0].path == hard_link
        );
    }

    /// Verifica que una cancelación previa impide iniciar el recorrido.
    #[test]
    fn cancellation_stops_before_scanning() {
        let directory = tempfile::tempdir().unwrap();
        let cancelled = Arc::new(AtomicBool::new(true));
        let error = analyze_storage(directory.path(), StorageScanOptions::default(), cancelled)
            .unwrap_err();
        assert!(matches!(error, StorageAnalysisError::Cancelled));
    }

    /// Verifica que el análisis no sigue enlaces simbólicos de directorios.
    #[test]
    fn scan_does_not_follow_directory_symlinks() {
        let directory = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("outside.bin"), b"outside").unwrap();
        std::os::unix::fs::symlink(outside.path(), directory.path().join("link")).unwrap();

        let analysis = analyze_storage(
            directory.path(),
            StorageScanOptions {
                minimum_size: 0,
                ..Default::default()
            },
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

        assert_eq!(analysis.files_scanned, 0);
        assert_eq!(analysis.directories_scanned, 1);
        assert!(analysis.root.children.is_empty());
    }

    /// Verifica que un error de permisos no impide recorrer los demás objetivos.
    #[test]
    fn scan_continues_after_permission_denied() {
        use std::os::unix::fs::PermissionsExt;

        // Root se salta los permisos de directorio, así que este caso necesita un usuario
        // corriente.
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let private = directory.path().join("private");
        fs::create_dir(&private).unwrap();
        fs::write(private.join("hidden.bin"), b"hidden").unwrap();
        let readable = directory.path().join("readable.bin");
        fs::write(&readable, b"readable").unwrap();
        fs::set_permissions(&private, fs::Permissions::from_mode(0o000)).unwrap();

        let result = analyze_storage(
            directory.path(),
            StorageScanOptions {
                minimum_size: 0,
                ..Default::default()
            },
            Arc::new(AtomicBool::new(false)),
        );
        fs::set_permissions(&private, fs::Permissions::from_mode(0o700)).unwrap();

        let analysis = result.unwrap();
        assert_eq!(analysis.files_scanned, 1);
        assert!(analysis.root.find(&readable).is_some());
        assert!(!analysis.skipped.is_empty());
    }

    /// Verifica que normalizar la selección elimina descendientes ya cubiertos por carpetas
    /// seleccionadas.
    #[test]
    fn target_normalization_removes_descendants_of_selected_folders() {
        let parent = TrashTarget {
            inventory: Default::default(),
            path: PathBuf::from("/tmp/analyzer/parent"),
            kind: StorageNodeKind::Directory,
            size: 100,
            device: 1,
            inode: 1,
        };
        let child = TrashTarget {
            inventory: Default::default(),
            path: parent.path.join("child.bin"),
            kind: StorageNodeKind::File,
            size: 50,
            device: 1,
            inode: 2,
        };

        let normalized = normalize_targets(&[child, parent.clone()]);
        assert_eq!(normalized.len(), 1);
        assert_eq!(normalized[0].path, parent.path);
    }

    /// Verifica que la normalización conserva la primera coincidencia y no confunde carpetas de
    /// nombres parecidos.
    #[test]
    fn normalization_preserves_first_duplicate_and_similarly_named_siblings() {
        let folder = TrashTarget {
            inventory: Default::default(),
            path: PathBuf::from("/root/data"),
            kind: StorageNodeKind::Directory,
            size: 0,
            device: 1,
            inode: 1,
        };
        let file = TrashTarget {
            inventory: Default::default(),
            path: PathBuf::from("/root/data-old/file"),
            kind: StorageNodeKind::File,
            inode: 2,
            ..folder.clone()
        };
        let duplicate = TrashTarget {
            inventory: Default::default(),
            inode: 3,
            ..file.clone()
        };
        let result = normalize_targets(&[file, duplicate, folder]);
        assert_eq!(result.iter().map(|t| t.inode).collect::<Vec<_>>(), [1, 2]);
    }

    /// Verifica que la validación impide enviar a la papelera la raíz analizada.
    #[test]
    fn trash_validation_rejects_the_scan_root() {
        let directory = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(directory.path()).unwrap();
        let metadata = fs::metadata(&root).unwrap();
        let target = TrashTarget {
            inventory: Default::default(),
            path: root.clone(),
            kind: StorageNodeKind::Directory,
            size: allocated_size(&metadata),
            device: metadata.dev(),
            inode: metadata.ino(),
        };

        assert!(validate_trash_target(&root, &target).is_err());
    }

    /// Verifica que se rechazan objetivos modificados desde su revisión.
    #[test]
    fn trash_validation_rejects_changed_items() {
        let directory = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(directory.path()).unwrap();
        let file = root.join("large.bin");
        fs::write(&file, b"original").unwrap();
        let metadata = fs::metadata(&file).unwrap();
        let target = TrashTarget {
            inventory: Default::default(),
            path: file.clone(),
            kind: StorageNodeKind::File,
            size: allocated_size(&metadata),
            device: metadata.dev(),
            inode: metadata.ino(),
        };

        fs::rename(&file, root.join("original.bin")).unwrap();
        fs::write(&file, b"replacement").unwrap();

        assert!(validate_trash_target(&root, &target).is_err());
    }

    /// Verifica que «Eliminar» y «Borrado seguro» no pasan por la papelera.
    #[test]
    fn permanent_and_secure_removal_skip_the_trash() {
        let directory = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(directory.path()).unwrap();
        let target_of = |path: &Path, kind| {
            let metadata = fs::metadata(path).unwrap();
            TrashTarget {
                inventory: Arc::new(
                    WalkDir::new(path)
                        .into_iter()
                        .map(|e| {
                            let e = e.unwrap();
                            (e.path().to_owned(), Stamp::new(&e.metadata().unwrap()))
                        })
                        .collect(),
                ),
                path: path.to_path_buf(),
                kind,
                size: 10,
                device: metadata.dev(),
                inode: metadata.ino(),
            }
        };
        let file = root.join("big.bin");
        fs::write(&file, b"data").unwrap();
        let folder = root.join("folder");
        fs::create_dir_all(folder.join("inner")).unwrap();
        fs::write(folder.join("inner/a.bin"), b"data").unwrap();

        let result = remove_with_progress(
            &root,
            &[target_of(&file, StorageNodeKind::File)],
            RemovalMethod::Permanent,
            None,
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        assert_eq!(result.deleted_bytes, 10);
        assert_eq!(result.bytes_trashed(), 0);
        assert!(!file.exists());

        let result = remove_with_progress(
            &root,
            &[target_of(&folder, StorageNodeKind::Directory)],
            RemovalMethod::Secure,
            None,
        );
        assert!(result.failed.is_empty(), "{:?}", result.failed);
        assert_eq!(result.deleted_bytes, 10);
        assert!(!folder.exists());
    }

    fn audited(root: &Path, minimum_size: u64) -> StorageAnalysis {
        analyze_storage(
            root,
            StorageScanOptions {
                minimum_size,
                ..Default::default()
            },
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
    }
    fn reviewed(root: &Path, path: &Path) -> TrashTarget {
        let scan = audited(root, 0);
        TrashTarget::from_scan(scan.root.find(path).unwrap(), scan.inventory)
    }

    #[test]
    fn changed_folder_and_edited_file_require_a_new_scan() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let folder = root.join("folder");
        fs::create_dir(&folder).unwrap();
        let old = folder.join("old");
        fs::write(&old, b"original").unwrap();
        let dir = reviewed(&root, &folder);
        let file = reviewed(&root, &old);
        let extra = folder.join("new");
        fs::write(&extra, b"new").unwrap();
        let r = remove_with_progress(&root, &[dir], RemovalMethod::Permanent, None);
        assert_eq!(r.failed.len(), 1);
        assert!(old.exists() && extra.exists());
        fs::write(&old, vec![3; 65536]).unwrap();
        let r = remove_with_progress(&root, &[file], RemovalMethod::Secure, None);
        assert_eq!(r.failed.len(), 1);
        assert_eq!(fs::metadata(old).unwrap().len(), 65536);
    }

    #[test]
    fn hidden_removal_matches_fresh_scan_and_is_idempotent() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let path = root.join("small");
        fs::write(&path, b"x").unwrap();
        let mut scan = audited(&root, 100_000);
        fs::remove_file(&path).unwrap();
        let update = crate::services::removal_update::RemovalUpdate {
            paths: [path.clone()].into(),
            sizes: vec![(path, 1)],
            ..Default::default()
        };
        assert!(scan.apply_removed(&update));
        assert!(!scan.apply_removed(&update));
        let fresh = audited(&root, 100_000);
        assert_eq!(scan.root.size, fresh.root.size);
        assert_eq!(scan.files_scanned, 0);
    }

    #[test]
    fn open_file_blocks_secure_removal_alone_and_in_folder() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let folder = root.join("dir");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("open");
        fs::write(&path, vec![1; 8192]).unwrap();
        let mut child = std::process::Command::new("sleep")
            .arg("10")
            .stdin(fs::File::open(&path).unwrap())
            .spawn()
            .unwrap();
        for p in [&path, &folder] {
            let r = remove_with_progress(&root, &[reviewed(&root, p)], RemovalMethod::Secure, None);
            assert_eq!(r.failed.len(), 1);
            assert_eq!(r.deleted_bytes, 0);
        }
        child.kill().ok();
        child.wait().unwrap();
        assert_eq!(fs::metadata(path).unwrap().len(), 8192);
    }

    #[test]
    fn partial_removal_only_reports_confirmed_children() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let folder = root.join("dir");
        fs::create_dir(&folder).unwrap();
        let a = folder.join("a");
        let b = folder.join("b");
        fs::write(&a, b"one").unwrap();
        fs::write(&b, b"two").unwrap();
        let target = reviewed(&root, &folder);
        fs::write(&b, b"edited").unwrap();
        let mut r = TrashResult::default();
        delete_target(
            &target,
            vec![a.clone(), b.clone(), folder.clone()],
            false,
            &AtomicBool::new(false),
            &mut r,
            None,
        );
        assert_eq!(r.moved.len(), 1);
        assert_eq!(r.moved[0].0, a);
        assert_eq!(r.failed[0].0, b);
        assert!(folder.exists() && b.exists());
    }

    #[test]
    fn cancelled_batch_keeps_next_target() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        let path = root.join("file");
        fs::write(&path, b"data").unwrap();
        let progress = crate::services::CleanProgress::default();
        progress.cancelled.store(true, Ordering::Relaxed);
        let r = remove_with_progress(
            &root,
            &[reviewed(&root, &path)],
            RemovalMethod::Permanent,
            Some(&progress),
        );
        assert!(r.moved.is_empty() && path.exists());
    }

    #[test]
    fn indexed_update_on_wide_directory() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().canonicalize().unwrap();
        for i in 0..1500 {
            fs::write(root.join(i.to_string()), b"x").unwrap();
        }
        let mut scan = audited(&root, 0);
        let paths: HashSet<_> = (0..1000).map(|i| root.join(i.to_string())).collect();
        for p in &paths {
            fs::remove_file(p).unwrap();
        }
        let update = crate::services::removal_update::RemovalUpdate {
            paths,
            ..Default::default()
        };
        let t = std::time::Instant::now();
        assert!(scan.apply_removed(&update));
        eprintln!("1000 removed paths in {:?}", t.elapsed());
        assert_eq!(scan.files_scanned, 500);
        assert_eq!(scan.root.size, audited(&root, 0).root.size);
    }
}
