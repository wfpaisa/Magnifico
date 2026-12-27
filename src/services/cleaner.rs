use crate::models::{
    BrowserType, CleanError, CleanResult, FileEntry, RemovalMethod, ScanResult, TrashedFile,
};
use crate::services::open_files::open_file_ids;
use crate::services::secure_delete::{secure_delete_file, SecureOutcome};
use crate::services::SecurityAuditor;
use gio::prelude::FileExt;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use tracing::{debug, info, warn};
use walkdir::WalkDir;

const ALREADY_REMOVED_REASON: &str = "Already removed before cleanup reached it";
/// A partir de esta cantidad de archivos una limpieza no usa la papelera: cada archivo
/// movido genera su propia entrada, y una papelera con decenas de miles de entradas
/// bloquea el servicio de papelera del escritorio (y toda aplicación que hable con él).
pub const TRASH_MAX_FILES: usize = 5_000;

/// Cuenta archivos individuales y carpetas completas como entradas únicas para que el diálogo
/// refleje el límite TRASH_MAX_FILES, por encima del cual el método pasa a eliminación
/// permanente.
pub fn trash_entries(scan: &ScanResult) -> usize {
    let whole: HashSet<&Path> = scan.whole_dirs.iter().map(PathBuf::as_path).collect();
    if whole.is_empty() {
        return scan.files.len();
    }
    let mut units = HashSet::new();
    let mut individual = 0;
    for entry in scan
        .files
        .iter()
        .chain(&scan.directories)
        .chain(&scan.unit_dirs)
    {
        if let Some(root) = entry
            .path
            .ancestors()
            .filter(|dir| whole.contains(dir))
            .last()
        {
            units.insert(root);
        } else if !entry.is_directory {
            individual += 1;
        }
    }
    individual + units.len()
}

/// Obtiene la identidad del archivo para comprobar que sigue siendo el objetivo revisado.
pub fn file_id(metadata: &fs::Metadata) -> String {
    format!("l{}:{}", metadata.dev(), metadata.ino())
}

const IN_USE_REASON: &str = "In use by a running program — close it and clean again";

#[derive(Debug, Clone, Copy)]
pub struct CleanOptions {
    pub max_files_per_operation: usize,
    pub max_size_per_operation: u64,
    pub removal_method: RemovalMethod,
    /// Sobrescribe los datos de perfil de navegador (cookies, historial, sesiones) antes
    /// de borrarlos, sea cual diga `removal_method`.
    pub secure_browser_data: bool,
}

impl Default for CleanOptions {
    /// Construye los valores iniciales de este tipo para disponer de una configuración de
    /// referencia en la ejecución de limpieza.
    fn default() -> Self {
        Self {
            max_files_per_operation: usize::MAX,
            max_size_per_operation: u64::MAX,
            removal_method: RemovalMethod::Permanent,
            secure_browser_data: false,
        }
    }
}

/// Contadores vivos que la interfaz puede consultar mientras se ejecuta una limpieza.
#[derive(Debug, Default)]
pub struct CleanProgress {
    pub(crate) simulated: AtomicBool,
    pub(crate) simulated_percent: AtomicUsize,
    pub cancelled: Arc<AtomicBool>,
    /// Bytes retirados correctamente hasta el momento.
    pub bytes_done: AtomicU64,
    pub files_done: AtomicUsize,
}

/// Qué ocurrió con un archivo.
#[derive(Debug, Clone, PartialEq, Eq)]
enum FileOutcome {
    Deleted,
    Overwritten,
    Trashed(Option<String>),
}

/// Datos por limpieza calculados una sola vez, no por archivo.
struct CleanContext {
    open_files: HashSet<(u64, u64)>,
    trash_root: Option<PathBuf>,
    browser_profile_roots: Vec<PathBuf>,
    /// Se pidió la papelera, pero esta limpieza tiene demasiados archivos para ella.
    too_many_for_trash: bool,
}

impl CleanContext {
    fn new(open_files: HashSet<(u64, u64)>) -> Self {
        Self {
            open_files,
            trash_root: dirs::data_local_dir().map(|d| d.join("Trash")),
            browser_profile_roots: BrowserType::all()
                .iter()
                .flat_map(|b| b.config_roots())
                .collect(),
            too_many_for_trash: false,
        }
    }
}

pub struct Cleaner {
    security: SecurityAuditor,
    cancelled: Arc<AtomicBool>,
    options: CleanOptions,
    progress: Option<Arc<CleanProgress>>,
}

impl Cleaner {
    /// La confirmación usa las mismas excepciones que el borrado, sin consultar /proc.
    pub fn bypasses_trash(scan: &ScanResult, secure_browser_data: bool) -> bool {
        let context = CleanContext::new(HashSet::new());
        let cleaner = Self::with_options(CleanOptions {
            removal_method: RemovalMethod::Trash,
            secure_browser_data,
            ..Default::default()
        });
        scan.files
            .iter()
            .chain(&scan.directories)
            .any(|entry| cleaner.method_for(&entry.path, &context) != RemovalMethod::Trash)
    }

    /// Inicializa el estado y las dependencias de este componente para gestionar la ejecución
    /// de limpieza.
    pub fn new() -> Self {
        Self::with_options(CleanOptions::default())
    }

    /// Crea el limpiador con las opciones indicadas para aplicar la política de eliminación
    /// elegida.
    pub fn with_options(options: CleanOptions) -> Self {
        Self::with_options_and_cancellation(options, Arc::new(AtomicBool::new(false)))
    }

    /// Comparte las opciones y la cancelación para poder detener una limpieza en curso.
    pub fn with_options_and_cancellation(
        options: CleanOptions,
        cancelled: Arc<AtomicBool>,
    ) -> Self {
        // Los enlaces simbólicos a directorios nunca se recorren deliberadamente. Mantener
        // este campo en falso también protege a usuarios con una configuración antigua que
        // activaba la opción insegura ya retirada.
        let security = SecurityAuditor::new();

        Self {
            security,
            cancelled,
            options,
            progress: None,
        }
    }

    /// Conecta el receptor de progreso para informar de los elementos retirados durante la
    /// limpieza.
    pub fn with_progress(mut self, progress: Arc<CleanProgress>) -> Self {
        self.progress = Some(progress);
        self
    }

    /// Emite el avance confirmado para que la interfaz refleje el trabajo realmente completado.
    fn report(&self, size: u64) {
        if let Some(progress) = &self.progress {
            progress.bytes_done.fetch_add(size, Ordering::Relaxed);
            progress.files_done.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Activa la señal compartida para solicitar que la limpieza se detenga.
    #[cfg(test)]
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Consulta la señal para detener la limpieza cuando se solicita cancelarla.
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Comprueba las condiciones y los límites antes de permitir que la limpieza modifique
    /// archivos.
    pub fn validate_operation(&self, scan_result: &ScanResult) -> Result<(), String> {
        if scan_result.file_count > self.options.max_files_per_operation {
            return Err(crate::i18n::tr_args(
                "Cleanup blocked by safety limit: {count} files found, limit is {limit}.",
                &[
                    (
                        "{count}",
                        &crate::i18n::format_count(scan_result.file_count),
                    ),
                    (
                        "{limit}",
                        &crate::i18n::format_count(self.options.max_files_per_operation),
                    ),
                ],
            ));
        }

        if scan_result.total_size > self.options.max_size_per_operation {
            return Err(crate::i18n::tr_args(
                "Cleanup blocked by safety limit: {size} selected, limit is {limit} per operation. Raise the limit in Settings → Safety.",
                &[
                    ("{size}", &scan_result.formatted_size()),
                    (
                        "{limit}",
                        &bytesize::ByteSize(self.options.max_size_per_operation).to_string(),
                    ),
                ],
            ));
        }

        Ok(())
    }

    /// Simula la selección de limpieza para revisar sus efectos sin eliminar archivos.
    #[cfg(test)]
    pub fn dry_run(&self, scan_result: &ScanResult) -> CleanResult {
        let mut result = CleanResult::new();

        if let Err(reason) = self.validate_operation(scan_result) {
            result.blocked(reason);
            return result;
        }

        for file in &scan_result.files {
            if self.is_cancelled() {
                result.cancelled = true;
                break;
            }

            let audit = self.security.audit_for_deletion(&file.path);
            if audit.is_safe {
                result.add_deleted_file(file.path.clone(), file.size);
            } else {
                for v in audit.violations {
                    result.add_skipped(file.path.clone(), v.to_string());
                }
            }
        }

        for dir in &scan_result.directories {
            if self.is_cancelled() {
                result.cancelled = true;
                break;
            }

            let audit = self.security.audit_for_deletion(&dir.path);
            if audit.is_safe {
                result.add_deleted_directory(dir.path.clone());
            } else {
                for v in audit.violations {
                    result.add_skipped(dir.path.clone(), v.to_string());
                }
            }
        }

        result
    }

    /// Precalcula las rutas base de navegadores una vez por limpieza para evitar llamadas al
    /// sistema por cada archivo.
    fn browser_path_table() -> Vec<(BrowserType, PathBuf)> {
        let mut paths = Vec::new();
        for browser in BrowserType::all() {
            for root in browser
                .cache_roots()
                .into_iter()
                .chain(browser.config_roots())
            {
                paths.push((*browser, root));
            }
        }
        paths
    }

    /// Identifica el navegador asociado a una ruta para comprobar si sus datos pueden
    /// limpiarse.
    fn browser_for_path(table: &[(BrowserType, PathBuf)], path: &Path) -> Option<BrowserType> {
        table
            .iter()
            .find(|(_, base)| path.starts_with(base))
            .map(|(browser, _)| *browser)
    }

    /// Ejecuta la limpieza del resultado revisado con comprobaciones de seguridad, cancelación
    /// y registro de fallos.
    pub fn clean(&self, scan_result: &ScanResult) -> CleanResult {
        let mut result = CleanResult::new();

        if let Err(reason) = self.validate_operation(scan_result) {
            result.blocked(reason);
            warn!(
                "{}",
                result
                    .blocked_reason
                    .as_deref()
                    .unwrap_or("Cleanup blocked")
            );
            return result;
        }

        if self.is_cancelled() {
            result.cancelled = true;
            return result;
        }

        info!(
            "Starting cleanup: {} files, {} directories, {} total",
            scan_result.file_count,
            scan_result.dir_count,
            scan_result.formatted_size()
        );

        // Precalcula el estado de detección de navegadores una vez en lugar de reescanear
        // /proc y reconstruir las rutas base para cada archivo. Sin esto, una limpieza de
        // N archivos ejecuta N * 9 recorridos de directorios de /proc, lo que congela la
        // interfaz en resultados de análisis grandes.
        let browser_table = Self::browser_path_table();
        let running_browsers: HashSet<BrowserType> = BrowserType::running_browsers();
        let mut context = CleanContext::new(open_file_ids());

        // Decide solo con el análisis, el mismo recuento que muestra el diálogo de
        // confirmación, para que una carpeta que no puede ir como unidad jamás convierta
        // en permanente una limpieza que al usuario le dijeron que iba a la papelera.
        let entries = if self.options.removal_method == RemovalMethod::Trash {
            trash_entries(scan_result)
        } else {
            0
        };
        context.too_many_for_trash =
            self.options.removal_method == RemovalMethod::Trash && entries > TRASH_MAX_FILES;
        if context.too_many_for_trash {
            warn!(
                "{} files are too many for the trash (limit {}); deleting them permanently",
                entries, TRASH_MAX_FILES
            );
        }
        if super::simulation::active() {
            if let Err(reason) = super::simulation::prepare(self.progress.as_deref()) {
                result.cancelled = self.is_cancelled();
                if !result.cancelled {
                    result.add_failed(PathBuf::from("Simulación"), reason);
                }
                return result;
            }
            for file in scan_result.files.iter().chain(&scan_result.directories) {
                if self.is_cancelled() {
                    result.cancelled = true;
                    break;
                }
                if !file.is_directory {
                    match self.method_for(&file.path, &context) {
                        RemovalMethod::Trash => {
                            super::trash_store::simulate_move(&file.path, file.size);
                            result.files_trashed += 1;
                            result.trashed_files.push(crate::models::TrashedFile {
                                path: file.path.clone(),
                                size: file.size,
                                id: None,
                            });
                        }
                        RemovalMethod::Secure => result.files_overwritten += 1,
                        _ => {}
                    }
                }
                self.mark_removed(file, &mut result);
            }
            return result;
        }
        let handled = self.clean_whole_dirs(scan_result, &context, &browser_table, &mut result);

        for file in &scan_result.files {
            if handled.contains(&file.path) {
                continue;
            }
            if self.is_cancelled() {
                result.cancelled = true;
                warn!("Cleanup cancelled by user");
                break;
            }
            // Vuelve a comprobar si el navegador está en ejecución para evitar corrupción de
            // SQLite (mitigación de TOCTOU)
            if let Some(browser) = Self::browser_for_path(&browser_table, &file.path) {
                if running_browsers.contains(&browser) {
                    result.add_skipped(
                        file.path.clone(),
                        format!(
                            "{} is currently running — close it before cleaning to avoid data corruption",
                            browser.display_name()
                        ),
                    );
                    continue;
                }
            }

            let method = self.method_for(&file.path, &context);
            match self.delete_file(file, method, &context) {
                Ok((size, outcome)) => {
                    self.report(size);
                    result.add_deleted_file(file.path.clone(), size);
                    match &outcome {
                        FileOutcome::Overwritten => result.files_overwritten += 1,
                        FileOutcome::Trashed(id) => {
                            result.files_trashed += 1;
                            result.trashed_files.push(TrashedFile {
                                path: file.path.clone(),
                                size,
                                id: id.clone(),
                            });
                        }
                        FileOutcome::Deleted => {
                            if context.too_many_for_trash {
                                result.files_too_many_for_trash += 1;
                            }
                        }
                    }
                    debug!("Removed file ({:?}): {}", outcome, file.path.display());
                }
                Err(CleanError::AlreadyRemoved(_)) => {
                    result.add_skipped(file.path.clone(), ALREADY_REMOVED_REASON);
                    debug!("Already removed: {}", file.path.display());
                }
                Err(e @ CleanError::Changed(_)) => {
                    result.add_skipped(file.path.clone(), e.to_string());
                }
                Err(CleanError::InUse(_)) => {
                    result.add_skipped(file.path.clone(), IN_USE_REASON);
                    debug!("In use, kept: {}", file.path.display());
                }
                Err(e) => {
                    if matches!(e, CleanError::NoTrashSpace(_)) {
                        result.files_no_trash_space.insert(file.path.clone());
                    }
                    result.add_failed(file.path.clone(), e.to_string());
                    warn!("Failed to delete {}: {}", file.path.display(), e);
                }
            }
        }

        let mut dirs: Vec<&FileEntry> = scan_result.directories.iter().collect();
        dirs.sort_by_key(|entry| std::cmp::Reverse(entry.path.components().count()));

        for dir in dirs {
            if handled.contains(&dir.path) {
                continue;
            }
            if self.is_cancelled() {
                result.cancelled = true;
                break;
            }

            match self.delete_directory(dir) {
                Ok(()) => {
                    result.add_deleted_directory(dir.path.clone());
                    debug!("Deleted directory: {}", dir.path.display());
                }
                Err(e) => {
                    if matches!(e, CleanError::DirectoryNotEmpty(_)) {
                        result.add_skipped(
                            dir.path.clone(),
                            "Directory was preserved because it is not empty",
                        );
                    } else if matches!(e, CleanError::Changed(_)) {
                        result.add_skipped(dir.path.clone(), e.to_string());
                    } else if matches!(e, CleanError::AlreadyRemoved(_)) {
                        result.add_skipped(dir.path.clone(), ALREADY_REMOVED_REASON);
                    } else {
                        result.add_failed(dir.path.clone(), e.to_string());
                        warn!("Failed to delete directory {}: {}", dir.path.display(), e);
                    }
                }
            }
        }

        info!(
            "Cleanup complete: {} files deleted, {} freed, {} failed",
            result.files_deleted_count(),
            result.formatted_bytes_freed(),
            result.failed_count()
        );

        result
    }

    /// Retira carpetas completas solo si siguen siendo propias, auditadas y libres de datos de
    /// navegador, archivos abiertos o entradas especiales; en otro caso procesa archivos
    /// individuales y devuelve las rutas ya atendidas.
    fn clean_whole_dirs(
        &self,
        scan_result: &ScanResult,
        context: &CleanContext,
        browser_table: &[(BrowserType, PathBuf)],
        result: &mut CleanResult,
    ) -> HashSet<PathBuf> {
        let mut handled = HashSet::new();
        if scan_result.whole_dirs.is_empty() {
            return handled;
        }

        // Solo las carpetas más externas: una anidada se va con su padre.
        let mut roots: Vec<&PathBuf> = scan_result.whole_dirs.iter().collect();
        roots.sort_by_key(|dir| dir.components().count());
        let mut units: HashSet<&Path> = HashSet::new();
        for root in roots {
            if !root.ancestors().any(|dir| units.contains(dir)) {
                units.insert(root.as_path());
            }
        }

        // Una tabla por raíz evita duplicar entradas al combinar varios análisis.
        let mut members: HashMap<&Path, HashMap<&Path, &FileEntry>> = HashMap::new();
        for entry in scan_result
            .unit_dirs
            .iter()
            .chain(&scan_result.directories)
            .chain(&scan_result.files)
        {
            if let Some(root) = entry
                .path
                .ancestors()
                .find_map(|dir| units.get(dir).copied())
            {
                members.entry(root).or_default().insert(&entry.path, entry);
            }
        }

        for (root, expected) in members {
            if self.is_cancelled() {
                break;
            }
            let method = self.method_for(root, context);
            if method == RemovalMethod::Secure
                || browser_table
                    .iter()
                    .any(|(_, base)| root.starts_with(base) || base.starts_with(root))
            {
                continue;
            }
            let Some((metadata, entries)) = self.verified_tree(root, context, expected) else {
                continue;
            };
            if self.is_cancelled() {
                result.cancelled = true;
                break;
            }
            if method == RemovalMethod::Trash {
                if let Err(error) = gio::File::for_path(root).trash(None::<&gio::Cancellable>) {
                    warn!(
                        "Could not trash {} as a whole ({error}); going file by file",
                        root.display()
                    );
                    continue;
                }
                let files = entries.iter().filter(|entry| !entry.is_directory);
                let size = files.clone().map(|file| file.size).sum();
                result.files_trashed += files.count();
                result.trashed_files.push(TrashedFile {
                    path: root.to_path_buf(),
                    size,
                    id: Some(file_id(&metadata)),
                });
                for entry in entries {
                    self.mark_removed(entry, result);
                    handled.insert(entry.path.clone());
                }
                continue;
            }

            // Solo se retiran rutas del inventario. Un archivo nuevo impide quitar
            // su carpeta y los fallos se reevalúan en la pasada individual.
            for entry in entries {
                if self.is_cancelled() {
                    result.cancelled = true;
                    break;
                }
                let path = &entry.path;
                let Ok(current) = fs::symlink_metadata(path) else {
                    continue;
                };
                if !entry.matches_scan(&current) {
                    continue;
                }
                let removed = if entry.is_directory {
                    fs::remove_dir(path)
                } else {
                    fs::remove_file(path)
                };
                if removed.is_ok() {
                    self.mark_removed(entry, result);
                    handled.insert(path.clone());
                    if context.too_many_for_trash && !entry.is_directory {
                        result.files_too_many_for_trash += 1;
                    }
                }
            }
        }
        handled
    }

    /// Registra las rutas y tamaños eliminados para descontarlos del inventario y del progreso.
    fn mark_removed(&self, entry: &FileEntry, result: &mut CleanResult) {
        if entry.is_directory {
            result.add_deleted_directory(entry.path.clone());
        } else {
            self.report(entry.size);
            result.add_deleted_file(entry.path.clone(), entry.size);
        }
    }

    /// Comprueba el inventario completo y conserva el orden de hijos a padres para
    /// retirar solo entradas verificadas, sin volver a recorrer ni ordenar el árbol.
    fn verified_tree<'a>(
        &self,
        root: &Path,
        context: &CleanContext,
        mut expected: HashMap<&Path, &'a FileEntry>,
    ) -> Option<(fs::Metadata, Vec<&'a FileEntry>)> {
        if !self.security.audit_for_deletion(root).is_safe {
            return None;
        }
        let metadata = self.security.verify_before_deletion(root).ok()?;
        if !metadata.is_dir() {
            return None;
        }
        let mut verified = Vec::with_capacity(expected.len());
        for entry in WalkDir::new(root).follow_links(false).contents_first(true) {
            if self.is_cancelled() {
                return None;
            }
            let entry = entry.ok()?;
            // Sin seguir enlaces, esta es la propia entrada.
            let meta = entry.metadata().ok()?;
            let file_type = meta.file_type();
            let reviewed = expected.remove(entry.path())?;
            if !reviewed.matches_scan(&meta)
                || !(file_type.is_file() || file_type.is_dir() || file_type.is_symlink())
                || meta.uid() != metadata.uid()
                || (file_type.is_file() && context.open_files.contains(&(meta.dev(), meta.ino())))
            {
                debug!(
                    "{} cannot go as a whole: {}",
                    root.display(),
                    entry.path().display()
                );
                return None;
            }
            verified.push(reviewed);
        }
        expected.is_empty().then_some((metadata, verified))
    }

    /// Verifica que el objetivo sigue existiendo para distinguir los elementos ya retirados de
    /// los errores reales.
    fn ensure_present(path: &Path) -> Result<(), CleanError> {
        match fs::symlink_metadata(path) {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Err(CleanError::AlreadyRemoved(path.to_path_buf()))
            }
            _ => Ok(()),
        }
    }

    /// Clasifica un error de eliminación para registrar correctamente fallos y objetivos
    /// desaparecidos.
    fn removal_error(path: &Path, error: std::io::Error) -> CleanError {
        match error.kind() {
            ErrorKind::NotFound => CleanError::AlreadyRemoved(path.to_path_buf()),
            ErrorKind::PermissionDenied => CleanError::PermissionDenied(path.to_path_buf()),
            _ => CleanError::IoError(error),
        }
    }

    /// Selecciona el método de borrado adecuado; evita enviar la papelera a sí misma y respeta
    /// la protección de datos privados.
    fn method_for(&self, path: &Path, context: &CleanContext) -> RemovalMethod {
        let in_trash = context
            .trash_root
            .as_ref()
            .is_some_and(|root| path.starts_with(root));
        let browser_profile = self.options.secure_browser_data
            && context
                .browser_profile_roots
                .iter()
                .any(|root| path.starts_with(root));

        match self.options.removal_method {
            RemovalMethod::Secure => RemovalMethod::Secure,
            _ if browser_profile => RemovalMethod::Secure,
            RemovalMethod::Trash if !in_trash && !context.too_many_for_trash => {
                RemovalMethod::Trash
            }
            _ => RemovalMethod::Permanent,
        }
    }

    /// Revalida y elimina un archivo con el método elegido para aplicar la política de
    /// seguridad de la limpieza.
    fn delete_file(
        &self,
        entry: &FileEntry,
        method: RemovalMethod,
        context: &CleanContext,
    ) -> Result<(u64, FileOutcome), CleanError> {
        let path = entry.path.as_path();
        Self::ensure_present(path)?;

        let audit = self.security.audit_for_deletion(path);
        if !audit.is_safe {
            let violation = audit
                .violations
                .into_iter()
                .next()
                .map(|v| v.to_string())
                .unwrap_or_else(|| "Unknown security violation".to_string());
            return Err(CleanError::SecurityViolation(violation));
        }

        let metadata = self.security.verify_before_deletion(path).map_err(|e| {
            // La entrada puede haber desaparecido tras la comprobación de presencia anterior.
            Self::ensure_present(path)
                .err()
                .unwrap_or_else(|| CleanError::SecurityViolation(e.to_string()))
        })?;

        if !entry.matches_scan(&metadata) {
            return Err(CleanError::Changed(path.to_path_buf()));
        }
        let actual_size = metadata.len();

        if context
            .open_files
            .contains(&(metadata.dev(), metadata.ino()))
        {
            return Err(CleanError::InUse(path.to_path_buf()));
        }

        let outcome = match method {
            RemovalMethod::Permanent => {
                fs::remove_file(path).map_err(|e| Self::removal_error(path, e))?;
                FileOutcome::Deleted
            }
            RemovalMethod::Trash => {
                let id = Some(file_id(&metadata));
                gio::File::for_path(path)
                    .trash(None::<&gio::Cancellable>)
                    .map_err(|e| {
                        Self::ensure_present(path).err().unwrap_or_else(|| {
                            if e.matches(gio::IOErrorEnum::NoSpace) {
                                return CleanError::NoTrashSpace(path.to_path_buf());
                            }
                            CleanError::IoError(std::io::Error::other(format!(
                                "Could not move to trash: {}",
                                e.message()
                            )))
                        })
                    })?;
                FileOutcome::Trashed(id)
            }
            RemovalMethod::Secure => {
                if !metadata.file_type().is_file() {
                    // Sockets, FIFO y similares no contienen datos que sobrescribir.
                    fs::remove_file(path).map_err(|e| Self::removal_error(path, e))?;
                    FileOutcome::Deleted
                } else {
                    match secure_delete_file(path, &metadata, &self.cancelled) {
                        Ok(SecureOutcome::Overwritten) => FileOutcome::Overwritten,
                        Ok(SecureOutcome::UnlinkedOnlyHardLinked) => FileOutcome::Deleted,
                        Err(e) => return Err(Self::removal_error(path, e)),
                    }
                }
            }
        };

        Ok((actual_size, outcome))
    }

    /// Revalida y elimina un directorio para completar la limpieza sin ignorar sus
    /// restricciones.
    fn delete_directory(&self, entry: &FileEntry) -> Result<(), CleanError> {
        let path = entry.path.as_path();
        Self::ensure_present(path)?;

        let audit = self.security.audit_for_deletion(path);
        if !audit.is_safe {
            let violation = audit
                .violations
                .into_iter()
                .next()
                .map(|v| v.to_string())
                .unwrap_or_else(|| "Unknown security violation".to_string());
            return Err(CleanError::SecurityViolation(violation));
        }

        let metadata = self.security.verify_before_deletion(path).map_err(|e| {
            // La entrada puede haber desaparecido tras la comprobación de presencia anterior.
            Self::ensure_present(path)
                .err()
                .unwrap_or_else(|| CleanError::SecurityViolation(e.to_string()))
        })?;

        if !entry.matches_scan(&metadata) {
            return Err(CleanError::Changed(path.to_path_buf()));
        }
        let is_empty = path
            .read_dir()
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);

        if !is_empty {
            return Err(CleanError::DirectoryNotEmpty(path.to_path_buf()));
        }

        fs::remove_dir(path).map_err(|e| Self::removal_error(path, e))?;

        Ok(())
    }
}

impl Default for Cleaner {
    /// Construye los valores iniciales de este tipo para disponer de una configuración de
    /// referencia en la ejecución de limpieza.
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifica que el recuento de papelera no duplica archivos incluidos en carpetas
    /// completas.
    #[test]
    fn trash_count_skips_files_inside_whole_folders() {
        let mut scan = ScanResult::new();
        for i in 0..TRASH_MAX_FILES + 10 {
            scan.add_file(FileEntry::new(
                PathBuf::from(format!("/home/u/p/target/debug/f{i}")),
                1,
                false,
                false,
            ));
        }
        scan.add_file(FileEntry::new(
            PathBuf::from("/home/u/p/target/loose"),
            1,
            false,
            false,
        ));
        assert_eq!(trash_entries(&scan), TRASH_MAX_FILES + 11);
        // La carpeta va a la papelera como una sola entrada además del archivo suelto.
        scan.whole_dirs
            .push(PathBuf::from("/home/u/p/target/debug"));
        assert_eq!(trash_entries(&scan), 2);
        scan.whole_dirs
            .push(PathBuf::from("/home/u/p/target/debug/sub"));
        assert_eq!(trash_entries(&scan), 2);
        scan.add_directory(FileEntry::new(
            PathBuf::from("/home/u/p/target/debug/sub"),
            0,
            true,
            false,
        ));
        assert_eq!(trash_entries(&scan), 2);
        // Una carpeta que solo comparte prefijo de nombre: sus archivos siguen contando.
        scan.whole_dirs = vec![PathBuf::from("/home/u/p/target/deb")];
        assert_eq!(trash_entries(&scan), TRASH_MAX_FILES + 11);
    }
    use std::fs::{self, File};
    use std::io::Write;
    use tempfile::TempDir;

    /// Prepara archivos de ejemplo en un directorio temporal para probar la limpieza de forma
    /// aislada.
    fn setup_test_dir() -> TempDir {
        let dir = TempDir::new().unwrap();

        let file1 = dir.path().join("test1.txt");
        let mut f = File::create(&file1).unwrap();
        f.write_all(b"test content 1").unwrap();

        let file2 = dir.path().join("test2.log");
        let mut f = File::create(&file2).unwrap();
        f.write_all(b"test content 2 longer").unwrap();

        let subdir = dir.path().join("subdir");
        fs::create_dir(&subdir).unwrap();

        let file3 = subdir.join("nested.txt");
        let mut f = File::create(&file3).unwrap();
        f.write_all(b"nested content").unwrap();

        dir
    }

    /// Verifica que el progreso suma solo los bytes retirados correctamente.
    #[test]
    fn progress_counts_only_successfully_removed_bytes() {
        let dir = setup_test_dir();
        let progress = Arc::new(CleanProgress::default());
        let cleaner = Cleaner::new().with_progress(progress.clone());
        let mut scan = ScanResult::new();
        scan.add_file(FileEntry::new(
            dir.path().join("missing"),
            1000,
            false,
            false,
        ));
        let path = dir.path().join("test1.txt");
        let actual = fs::metadata(&path).unwrap().len();
        scan.add_file(FileEntry::new(path, 999, false, false));
        let result = cleaner.clean(&scan);
        assert_eq!(progress.bytes_done.load(Ordering::Relaxed), actual);
        assert_eq!(result.bytes_freed, actual);
        assert_eq!(progress.files_done.load(Ordering::Relaxed), 1);
    }

    /// Verifica que la simulación no elimina archivos.
    #[test]
    fn test_dry_run_no_deletion() {
        let dir = setup_test_dir();
        let cleaner = Cleaner::new();

        let mut scan = ScanResult::new();
        let file = dir.path().join("test1.txt");
        scan.add_file(FileEntry::new(file.clone(), 14, false, false));

        let result = cleaner.dry_run(&scan);

        assert!(file.exists());
        assert_eq!(result.files_deleted_count(), 1);
    }

    /// Verifica que el modo seguro sobrescribe los archivos antes de retirarlos.
    #[test]
    fn secure_mode_overwrites_files() {
        let dir = setup_test_dir();
        let cleaner = Cleaner::with_options(CleanOptions {
            removal_method: RemovalMethod::Secure,
            ..CleanOptions::default()
        });
        let mut scan = ScanResult::new();
        let file = dir.path().join("test1.txt");
        scan.add_file(FileEntry::new(file.clone(), 14, false, false));

        let result = cleaner.clean(&scan);
        assert!(!file.exists());
        assert_eq!(result.files_deleted_count(), 1);
        assert_eq!(result.files_overwritten, 1);
    }

    /// Verifica que los archivos abiertos por otros procesos se conservan.
    #[test]
    fn files_open_in_another_program_are_kept() {
        let dir = setup_test_dir();
        let file = dir.path().join("test1.txt");
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .stdin(File::open(&file).unwrap())
            .spawn()
            .unwrap();

        let mut scan = ScanResult::new();
        scan.add_file(FileEntry::new(file.clone(), 14, false, false));
        let result = Cleaner::new().clean(&scan);
        child.kill().ok();
        child.wait().ok();

        assert!(file.exists());
        assert_eq!(result.files_deleted_count(), 0);
        assert_eq!(result.skipped.len(), 1);
    }

    /// Verifica que el método evita enviar la papelera a sí misma y protege los datos del
    /// navegador.
    #[test]
    fn removal_method_never_trashes_the_trash_and_secures_browser_data() {
        let trash = PathBuf::from("/home/u/.local/share/Trash");
        let profile = PathBuf::from("/home/u/.mozilla/firefox");
        let context = CleanContext {
            open_files: HashSet::new(),
            trash_root: Some(trash.clone()),
            browser_profile_roots: vec![profile.clone()],
            too_many_for_trash: false,
        };
        let with = |removal_method, secure_browser_data| {
            Cleaner::with_options(CleanOptions {
                removal_method,
                secure_browser_data,
                ..CleanOptions::default()
            })
        };

        let trash_mode = with(RemovalMethod::Trash, false);
        assert_eq!(
            trash_mode.method_for(&trash.join("files/a"), &context),
            RemovalMethod::Permanent
        );
        assert_eq!(
            trash_mode.method_for(Path::new("/home/u/.cache/x"), &context),
            RemovalMethod::Trash
        );
        let crowded = CleanContext {
            too_many_for_trash: true,
            ..context
        };
        assert_eq!(
            trash_mode.method_for(Path::new("/home/u/.cache/x"), &crowded),
            RemovalMethod::Permanent
        );
        let context = CleanContext {
            too_many_for_trash: false,
            ..crowded
        };

        let secure_browser = with(RemovalMethod::Trash, true);
        assert_eq!(
            secure_browser.method_for(&profile.join("cookies.sqlite"), &context),
            RemovalMethod::Secure
        );
        assert_eq!(
            with(RemovalMethod::Permanent, false).method_for(&profile.join("c"), &context),
            RemovalMethod::Permanent
        );
    }

    /// Verifica que la limpieza retira los archivos seleccionados.
    #[test]
    fn test_clean_deletes_files() {
        let dir = setup_test_dir();
        let cleaner = Cleaner::new();

        let mut scan = ScanResult::new();
        let file = dir.path().join("test1.txt");
        scan.add_file(FileEntry::new(file.clone(), 14, false, false));

        let result = cleaner.clean(&scan);
        assert_eq!(result.files_deleted_count(), 1);
        assert!(!file.exists());
    }

    /// Verifica que la limpieza responde a la cancelación.
    #[test]
    fn test_cancellation() {
        let cleaner = Cleaner::new();
        cleaner.cancel();

        let scan = ScanResult::new();
        let result = cleaner.clean(&scan);

        assert!(result.cancelled);
    }

    /// Verifica que los archivos desaparecidos después del análisis se omiten sin registrarlos
    /// como fallos.
    #[test]
    fn files_removed_after_the_scan_are_skipped_not_failed() {
        let dir = setup_test_dir();
        let cleaner = Cleaner::new();

        let mut scan = ScanResult::new();
        let vanished = dir.path().join("test1.txt");
        scan.add_file(FileEntry::new(vanished.clone(), 14, false, false));
        scan.add_file(FileEntry::new(
            dir.path().join("test2.log"),
            21,
            false,
            false,
        ));
        fs::remove_file(&vanished).unwrap();

        let result = cleaner.clean(&scan);
        assert!(
            result.failed.is_empty(),
            "unexpected failures: {:?}",
            result.failed
        );
        assert_eq!(result.files_deleted_count(), 1);
        assert_eq!(result.skipped.len(), 1);
        assert_eq!(result.skipped[0].0, vanished);
        assert_eq!(result.skipped[0].1, ALREADY_REMOVED_REASON);
    }

    /// Verifica que los directorios desaparecidos después del análisis se omiten sin
    /// registrarlos como fallos.
    #[test]
    fn directories_removed_after_the_scan_are_skipped_not_failed() {
        let dir = setup_test_dir();
        let cleaner = Cleaner::new();

        let gone = dir.path().join("gone");
        fs::create_dir(&gone).unwrap();
        let mut scan = ScanResult::new();
        scan.add_directory(FileEntry::new(gone.clone(), 0, true, false));
        fs::remove_dir(&gone).unwrap();

        let result = cleaner.clean(&scan);
        assert!(
            result.failed.is_empty(),
            "unexpected failures: {:?}",
            result.failed
        );
        assert_eq!(
            result.skipped,
            vec![(gone, ALREADY_REMOVED_REASON.to_string())]
        );
    }

    /// Verifica que superar el límite de archivos bloquea la limpieza.
    #[test]
    fn cleanup_is_blocked_when_file_limit_is_exceeded() {
        let dir = setup_test_dir();
        let cleaner = Cleaner::with_options(CleanOptions {
            max_files_per_operation: 1,
            ..CleanOptions::default()
        });

        let mut scan = ScanResult::new();
        scan.add_file(FileEntry::new(
            dir.path().join("test1.txt"),
            14,
            false,
            false,
        ));
        scan.add_file(FileEntry::new(
            dir.path().join("test2.log"),
            21,
            false,
            false,
        ));

        let result = cleaner.clean(&scan);
        assert!(result.is_blocked());
        assert!(dir.path().join("test1.txt").exists());
    }

    /// Construye un resultado con una carpeta completa para comprobar su eliminación como
    /// unidad.
    fn whole_folder(dir: &TempDir) -> (PathBuf, ScanResult) {
        let root = dir.path().join("store");
        for n in 0..50 {
            let sub = root.join(format!("pkg{}", n % 5));
            fs::create_dir_all(&sub).unwrap();
            fs::write(sub.join(format!("f{n}")), b"data").unwrap();
        }
        let scan = crate::services::Scanner::new().scan_paths(std::slice::from_ref(&root));
        (root, scan)
    }

    #[test]
    fn new_files_and_empty_folders_survive_whole_cleanup() {
        let dir = TempDir::new().unwrap();
        let (root, scan) = whole_folder(&dir);
        let extra = root.join("new");
        fs::write(&extra, b"new data").unwrap();
        fs::create_dir(root.join("new-folder")).unwrap();
        let result = Cleaner::new().clean(&scan);
        assert_eq!(fs::read(extra).unwrap(), b"new data");
        assert!(root.join("new-folder").is_dir());
        assert_eq!(result.files_deleted_count(), 50);
        assert_eq!(result.bytes_freed, 200);
        assert!(!result.deleted_directories.contains(&root));
    }

    #[test]
    fn missing_member_is_not_reported_as_removed() {
        let dir = TempDir::new().unwrap();
        let (_, scan) = whole_folder(&dir);
        let gone = &scan.files[0].path;
        fs::remove_file(gone).unwrap();
        let progress = Arc::new(CleanProgress::default());
        let result = Cleaner::new().with_progress(progress.clone()).clean(&scan);
        assert_eq!(result.files_deleted_count(), 49);
        assert_eq!(result.bytes_freed, 196);
        assert_eq!(progress.files_done.load(Ordering::Relaxed), 49);
        assert_eq!(progress.bytes_done.load(Ordering::Relaxed), 196);
        assert!(result.skipped.iter().any(|(path, _)| path == gone));
    }

    #[test]
    fn replaced_and_edited_files_survive_all_methods() {
        for removal_method in [
            RemovalMethod::Permanent,
            RemovalMethod::Secure,
            RemovalMethod::Trash,
        ] {
            let dir = TempDir::new().unwrap();
            let a = dir.path().join("a");
            let b = dir.path().join("b");
            fs::write(&a, b"old").unwrap();
            fs::write(&b, b"old").unwrap();
            let scan = crate::services::Scanner::new().scan_paths(&[a.clone(), b.clone()]);
            fs::rename(&a, dir.path().join("original")).unwrap();
            fs::write(&a, b"new").unwrap();
            fs::write(&b, b"changed").unwrap();
            let result = Cleaner::with_options(CleanOptions {
                removal_method,
                ..Default::default()
            })
            .clean(&scan);
            assert_eq!(result.skipped.len(), 2);
            assert_eq!(result.files_deleted_count(), 0);
            assert_eq!(fs::read(a).unwrap(), b"new");
            assert_eq!(fs::read(b).unwrap(), b"changed");
        }
    }

    #[test]
    fn changed_cache_member_survives_unit_cleanup() {
        let dir = TempDir::new().unwrap();
        let (root, _) = whole_folder(&dir);
        let scan = crate::services::Scanner::new().scan_directory(&root, false);
        let changed = root.join("pkg0/f0");
        fs::write(&changed, b"updated").unwrap();
        let result = Cleaner::new().clean(&scan);
        assert_eq!(result.files_deleted_count(), 49);
        assert_eq!(fs::read(changed).unwrap(), b"updated");
        assert!(!root.join("pkg1").exists());
    }

    #[test]
    fn retry_only_removes_confirmed_no_space_paths() {
        let dir = TempDir::new().unwrap();
        let (root, mut scan) = whole_folder(&dir);
        let retry = scan.files[0].path.clone();
        let kept = scan.files[1].path.clone();
        let mut result = CleanResult::new();
        result.add_skipped(kept.clone(), IN_USE_REASON);
        let mut other = CleanResult::new();
        other.files_no_trash_space.insert(retry.clone());
        result.merge(other);
        scan.retain_trash_retry(&result.files_no_trash_space);
        assert_eq!(
            (scan.file_count, scan.total_size, scan.dir_count),
            (1, 4, 0)
        );
        assert!(scan.whole_dirs.is_empty() && scan.unit_dirs.is_empty());
        let result = Cleaner::new().clean(&scan);
        assert_eq!(result.deleted_files, vec![retry]);
        assert!(kept.exists() && root.exists());
    }

    #[test]
    fn browser_preview_respects_secure_setting() {
        let mut scan = ScanResult::new();
        let path = BrowserType::Firefox.config_roots()[0].join("cookies.sqlite");
        scan.add_file(FileEntry::new(path, 10, false, false));
        assert!(Cleaner::bypasses_trash(&scan, true));
        assert!(!Cleaner::bypasses_trash(&scan, false));
    }

    #[test]
    fn trash_bytes_are_not_immediately_freed() {
        let mut result = CleanResult::new();
        result.add_deleted_file("a".into(), 40);
        result.add_deleted_file("b".into(), 20);
        result.trashed_files.push(TrashedFile {
            path: "a".into(),
            size: 40,
            id: None,
        });
        assert_eq!(
            result.formatted_bytes_freed(),
            bytesize::ByteSize(20).to_string()
        );
    }

    /// Verifica que una carpeta completa se procesa como una unidad.
    #[test]
    fn a_whole_folder_goes_in_one_operation() {
        let dir = TempDir::new().unwrap();
        let (root, scan) = whole_folder(&dir);
        assert_eq!(scan.whole_dirs, vec![root.clone()]);

        let result = Cleaner::new().clean(&scan);
        assert!(!root.exists());
        assert_eq!(result.files_deleted_count(), 50);
        assert_eq!(result.bytes_freed, 200);
        assert!(result.failed.is_empty() && result.skipped.is_empty());
    }

    /// Verifica que una carpeta con archivos abiertos se procesa por archivo en lugar de
    /// retirarse completa.
    #[test]
    fn a_folder_with_an_open_file_falls_back_to_file_by_file() {
        let dir = TempDir::new().unwrap();
        let (root, scan) = whole_folder(&dir);
        let held = root.join("pkg0/f0");
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .stdin(File::open(&held).unwrap())
            .spawn()
            .unwrap();
        let result = Cleaner::new().clean(&scan);
        child.kill().ok();
        child.wait().ok();

        assert!(held.exists());
        assert_eq!(result.files_deleted_count(), 49);
        assert_eq!(result.skipped.len(), 3, "{:?}", result.skipped);
    }

    /// Verifica que un análisis filtrado no marca carpetas como completamente seleccionadas.
    #[test]
    fn filtered_scans_are_never_whole() {
        let dir = TempDir::new().unwrap();
        let (root, _) = whole_folder(&dir);
        let scanner = crate::services::Scanner::new();
        let filtered = scanner.scan_directory_with_options(&root, true, Some("f1*"), 0);
        assert!(filtered.whole_dirs.is_empty());
        // Las reglas personalizadas de «solo archivos» conservan la estructura de carpetas.
        let files_only = scanner.scan_directory_with_options(&root, false, None, 0);
        assert!(files_only.whole_dirs.is_empty());
        // Las reglas de caché vacían la carpeta por sus subcarpetas directas.
        let cache = scanner.scan_directory(&root, false);
        assert_eq!(cache.whole_dirs.len(), 5);
    }
}
