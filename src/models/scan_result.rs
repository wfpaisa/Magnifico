use std::collections::HashSet;
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Clone)]
pub struct FileEntry {
    pub path: PathBuf,
    pub size: u64,
    pub is_directory: bool,
    pub is_symlink: bool,
    snapshot: Option<Snapshot>,
}

#[derive(Debug, Clone, PartialEq)]
struct Snapshot {
    device: u64,
    inode: u64,
    // Al retirar hijos cambia la fecha del directorio, pero no su identidad.
    file: Option<(u64, i64, i64)>,
}

impl Snapshot {
    fn capture(meta: &Metadata) -> Self {
        Self {
            device: meta.dev(),
            inode: meta.ino(),
            file: (!meta.is_dir()).then(|| (meta.len(), meta.mtime(), meta.mtime_nsec())),
        }
    }
}

impl FileEntry {
    /// Reutiliza los metadatos del recorrido para identificar el objeto revisado sin otra lectura.
    pub fn scanned(path: PathBuf, size: u64, meta: &Metadata) -> Self {
        Self {
            path,
            size,
            is_directory: meta.is_dir(),
            is_symlink: meta.is_symlink(),
            snapshot: Some(Snapshot::capture(meta)),
        }
    }

    /// Una ruta reutilizada o un archivo editado requieren un nuevo análisis.
    pub fn matches_scan(&self, meta: &Metadata) -> bool {
        self.is_directory == meta.is_dir()
            && self.is_symlink == meta.is_symlink()
            && self.snapshot.as_ref() == Some(&Snapshot::capture(meta))
    }

    /// Inicializa el estado y las dependencias de este componente para gestionar los resultados
    /// de análisis y limpieza.
    #[cfg(test)]
    pub fn new(path: PathBuf, size: u64, is_directory: bool, is_symlink: bool) -> Self {
        let snapshot = std::fs::symlink_metadata(&path)
            .ok()
            .map(|m| Snapshot::capture(&m));
        Self {
            snapshot,
            path,
            size,
            is_directory,
            is_symlink,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ScanResult {
    pub files: Vec<FileEntry>,
    pub directories: Vec<FileEntry>,
    pub total_size: u64,
    pub file_count: usize,
    pub dir_count: usize,
    /// Carpetas cuyo contenido completo está en `files`/`directories`, sin
    /// dejar nada fuera. El limpiador puede retirar cada una como una unidad.
    pub whole_dirs: Vec<PathBuf>,
    /// Directorios de caché que solo pueden retirarse dentro de una unidad completa.
    pub unit_dirs: Vec<FileEntry>,
    pub skipped: Vec<(PathBuf, String)>,
    pub security_violations: Vec<String>,
    pub errors: Vec<String>,
    pub cancelled: bool,
}

impl ScanResult {
    /// Inicializa el estado y las dependencias de este componente para gestionar los resultados
    /// de análisis y limpieza.
    pub fn new() -> Self {
        Self::default()
    }

    /// Añade un archivo al resultado y contabiliza su tamaño para mantener el total del
    /// análisis.
    pub fn add_file(&mut self, entry: FileEntry) {
        // Con un disco elegido, lo que vive en otros discos no cuenta.
        if !crate::services::disk_scope::includes(&entry.path) {
            return;
        }
        self.total_size += entry.size;
        self.file_count += 1;
        self.files.push(entry);
    }

    /// Registra un directorio candidato para conservar su participación en el resultado de
    /// limpieza.
    pub fn add_directory(&mut self, entry: FileEntry) {
        if !crate::services::disk_scope::includes(&entry.path) {
            return;
        }
        self.dir_count += 1;
        self.directories.push(entry);
    }

    /// Registra un objetivo omitido y su motivo para explicar por qué no se procesó.
    pub fn add_skipped(&mut self, path: PathBuf, reason: impl Into<String>) {
        self.skipped.push((path, reason.into()));
    }

    /// Registra una infracción de seguridad para impedir que pase inadvertida en el resultado.
    pub fn add_security_violation(&mut self, violation: impl Into<String>) {
        self.security_violations.push(violation.into());
    }

    /// Acumula un error del análisis para informar de los problemas sin perder los resultados
    /// válidos.
    pub fn add_error(&mut self, error: impl Into<String>) {
        self.errors.push(error.into());
    }

    /// Combina resultados, conserva la cancelación y evita duplicar rutas o sus tamaños para
    /// mantener los totales coherentes.
    pub fn merge(&mut self, other: ScanResult) {
        self.merge_many(std::iter::once(other));
    }

    /// Conserva los índices de rutas entre grupos para evitar reconstruirlos por cada caché.
    pub(crate) fn merge_many(&mut self, scans: impl IntoIterator<Item = ScanResult>) {
        let mut seen_files: std::collections::HashSet<PathBuf> =
            self.files.iter().map(|entry| entry.path.clone()).collect();
        let mut seen_directories: std::collections::HashSet<PathBuf> = self
            .directories
            .iter()
            .map(|entry| entry.path.clone())
            .collect();
        let mut seen_whole: HashSet<_> = self.whole_dirs.iter().cloned().collect();
        for other in scans {
            for file in other.files {
                if seen_files.insert(file.path.clone()) {
                    self.add_file(file);
                }
            }

            for directory in other.directories {
                if seen_directories.insert(directory.path.clone()) {
                    self.add_directory(directory);
                }
            }
            self.unit_dirs.extend(other.unit_dirs);
            for dir in other.whole_dirs {
                if crate::services::disk_scope::includes(&dir) && seen_whole.insert(dir.clone()) {
                    self.whole_dirs.push(dir);
                }
            }
            self.skipped.extend(other.skipped);
            self.security_violations.extend(other.security_violations);
            self.errors.extend(other.errors);
            self.cancelled |= other.cancelled;
        }
    }

    /// Comprueba si hubo rechazos de seguridad para adaptar la revisión del resultado.
    pub fn has_security_violations(&self) -> bool {
        !self.security_violations.is_empty()
    }

    /// Comprueba si no hay objetivos para evitar ofrecer una limpieza sin contenido.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.directories.is_empty()
    }

    /// El permiso de reintento se limita a archivos concretos, nunca a sus carpetas.
    pub fn retain_trash_retry(&mut self, paths: &HashSet<PathBuf>) {
        self.files.retain(|entry| paths.contains(&entry.path));
        self.directories.clear();
        self.unit_dirs.clear();
        self.whole_dirs.clear();
        self.dir_count = 0;
        self.file_count = self.files.len();
        self.total_size = self.files.iter().map(|entry| entry.size).sum();
    }

    /// Retira los elementos limpiados y conserva los fallidos para reflejar el resultado real.
    pub fn remove_cleaned(&mut self, cleaned_paths: &HashSet<PathBuf>) {
        let remains = |entry: &FileEntry| {
            !entry
                .path
                .ancestors()
                .any(|path| cleaned_paths.contains(path))
        };
        self.files.retain(remains);
        self.directories.retain(remains);
        self.unit_dirs.retain(remains);
        self.whole_dirs
            .retain(|dir| !dir.ancestors().any(|path| cleaned_paths.contains(path)));
        self.file_count = self.files.len();
        self.dir_count = self.directories.len();
        self.total_size = self.files.iter().map(|entry| entry.size).sum();
    }

    /// Formatea el tamaño total para mostrar el espacio analizado de forma legible.
    pub fn formatted_size(&self) -> String {
        bytesize::ByteSize(self.total_size).to_string()
    }
}

#[derive(Debug, Error)]
pub enum CleanError {
    #[error("Changed since scan: {0}")]
    Changed(PathBuf),

    #[error("Permission denied: {0}")]
    PermissionDenied(PathBuf),

    #[error("Security violation: {0}")]
    SecurityViolation(String),

    #[error("IO error: {0}")]
    IoError(#[from] std::io::Error),

    #[error("Directory not empty: {0}")]
    DirectoryNotEmpty(PathBuf),

    #[error("Already removed: {0}")]
    AlreadyRemoved(PathBuf),

    #[error("In use by a running program: {0}")]
    InUse(PathBuf),

    #[error("Not enough disk space to move it to Trash: {0}")]
    NoTrashSpace(PathBuf),
}

/// Identidad capturada antes de una migración exitosa a la papelera.
#[derive(Debug, Clone)]
pub struct TrashedFile {
    pub path: PathBuf,
    pub size: u64,
    pub id: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CleanResult {
    pub deleted_files: Vec<PathBuf>,
    pub deleted_directories: Vec<PathBuf>,
    pub bytes_freed: u64,
    /// Tamaños de las eliminaciones de archivos exitosas, reutilizados para actualizar el
    /// inventario local.
    pub removed_sizes: Vec<(PathBuf, u64)>,
    pub failed: Vec<(PathBuf, String)>,
    pub skipped: Vec<(PathBuf, String)>,
    pub cancelled: bool,
    pub blocked_reason: Option<String>,
    /// Archivos cuyo contenido se sobrescribió antes de eliminarlos.
    pub files_overwritten: usize,
    /// Archivos movidos a la papelera en lugar de eliminarse.
    pub files_trashed: usize,
    /// Rutas y tamaños originales de las migraciones exitosas, para borrar con precisión en la
    /// papelera.
    pub trashed_files: Vec<TrashedFile>,
    /// Archivos eliminados definitivamente porque eran demasiados para la papelera.
    pub files_too_many_for_trash: usize,
    /// Archivos que no se movieron a la papelera porque el disco está lleno. Se pueden
    /// reintentar sin papelera si el usuario lo autoriza.
    pub files_no_trash_space: HashSet<PathBuf>,
}

impl CleanResult {
    /// Inicializa el estado y las dependencias de este componente para gestionar los resultados
    /// de análisis y limpieza.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registra un archivo eliminado y sus bytes para informar del trabajo completado.
    pub fn add_deleted_file(&mut self, path: PathBuf, size: u64) {
        self.bytes_freed += size;
        self.removed_sizes.push((path.clone(), size));
        self.deleted_files.push(path);
    }

    /// Registra un directorio eliminado para mantener el inventario de rutas retiradas.
    pub fn add_deleted_directory(&mut self, path: PathBuf) {
        self.deleted_directories.push(path);
    }

    /// Registra un fallo individual para conservar sus detalles en el informe de limpieza.
    pub fn add_failed(&mut self, path: PathBuf, reason: impl Into<String>) {
        self.failed.push((path, reason.into()));
    }

    /// Registra un objetivo omitido y su motivo para explicar por qué no se procesó.
    pub fn add_skipped(&mut self, path: PathBuf, reason: impl Into<String>) {
        self.skipped.push((path, reason.into()));
    }

    /// Cuenta los archivos retirados correctamente para resumir el resultado de limpieza.
    pub fn files_deleted_count(&self) -> usize {
        self.deleted_files.len()
    }

    /// Cuenta los objetivos fallidos para advertir de resultados parciales.
    pub fn failed_count(&self) -> usize {
        self.failed.len()
    }

    /// Construye un resultado bloqueado con su motivo para comunicar que no se autorizó la
    /// limpieza.
    pub fn blocked(&mut self, reason: impl Into<String>) {
        self.blocked_reason = Some(reason.into());
    }

    /// Consulta si la operación fue bloqueada para distinguirla de una limpieza ejecutada.
    #[cfg(test)]
    pub fn is_blocked(&self) -> bool {
        self.blocked_reason.is_some()
    }

    /// Combina resultados, conserva la cancelación y evita duplicar rutas o sus tamaños para
    /// mantener los totales coherentes.
    pub fn merge(&mut self, other: CleanResult) {
        self.deleted_files.extend(other.deleted_files);
        self.removed_sizes.extend(other.removed_sizes);
        self.deleted_directories.extend(other.deleted_directories);
        self.bytes_freed += other.bytes_freed;
        self.failed.extend(other.failed);
        self.skipped.extend(other.skipped);
        self.cancelled |= other.cancelled;
        if self.blocked_reason.is_none() {
            self.blocked_reason = other.blocked_reason;
        }
        self.files_overwritten += other.files_overwritten;
        self.files_trashed += other.files_trashed;
        self.trashed_files.extend(other.trashed_files);
        self.files_too_many_for_trash += other.files_too_many_for_trash;
        self.files_no_trash_space.extend(other.files_no_trash_space);
    }

    /// Formatea los bytes liberados para presentar un resumen legible de la limpieza.
    pub fn formatted_bytes_freed(&self) -> String {
        let trashed = self.trashed_files.iter().map(|entry| entry.size).sum();
        bytesize::ByteSize(self.bytes_freed.saturating_sub(trashed)).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batch_merge_counts_shared_paths_once_across_groups() {
        let mut merged = ScanResult::new();
        merged.merge_many((0..100).map(|n| {
            let mut group = ScanResult::new();
            group.add_file(FileEntry::new("/tmp/shared".into(), 5, false, false));
            group.add_file(FileEntry::new(
                format!("/tmp/item-{n}").into(),
                2,
                false,
                false,
            ));
            group.whole_dirs.push("/tmp/common-dir".into());
            group.cancelled = n == 10;
            group
        }));
        assert_eq!(merged.file_count, 101);
        assert_eq!(merged.total_size, 205);
        assert_eq!(merged.whole_dirs.len(), 1);
        assert!(merged.cancelled);
    }

    /// Verifica que combinar resultados no duplica rutas ni sus tamaños.
    #[test]
    fn merge_deduplicates_paths_and_totals() {
        let path = PathBuf::from("/tmp/magnifico-test/cache.bin");
        let entry = FileEntry::new(path, 1_000, false, false);
        let mut first = ScanResult::new();
        first.add_file(entry.clone());
        let mut second = ScanResult::new();
        second.add_file(entry);

        first.merge(second);

        assert_eq!(first.file_count, 1);
        assert_eq!(first.total_size, 1_000);
        assert_eq!(first.files.len(), 1);
    }

    /// Verifica que la cancelación se conserva al combinar resultados.
    #[test]
    fn merge_propagates_cancellation() {
        let mut first = ScanResult::new();
        let mut second = ScanResult::new();
        second.cancelled = true;
        first.merge(second);
        assert!(first.cancelled);
    }
}
