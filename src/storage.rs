//! Almacenamiento persistente de la configuración y las reglas de la aplicación.

use crate::models::{AppRule, AppSettings, BrowserRule, BrowserType, CustomRule, SystemRule};
use serde::{de::DeserializeOwned, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;
use thiserror::Error;
use tracing::{debug, error, warn};

const CONFIG_DIR_NAME: &str = "magnifico";

#[derive(Error, Debug)]
pub enum StorageError {
    #[error("Lock poisoned: {context}")]
    LockPoisoned { context: String },

    #[error("Failed to read file '{path}': {source}")]
    ReadFile {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("Failed to write file '{path}': {source}")]
    WriteFile {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("Failed to parse JSON from '{path}': {source}")]
    ParseJson {
        path: PathBuf,
        source: serde_json::Error,
    },

    #[error("Failed to serialize to JSON: {0}")]
    SerializeJson(#[from] serde_json::Error),

    #[error("Failed to create config directory '{path}': {source}")]
    CreateDir {
        path: PathBuf,
        source: std::io::Error,
    },
}

pub type StorageResult<T> = Result<T, StorageError>;

pub trait Enableable {
    /// Consulta si el elemento está habilitado para incluirlo en las operaciones
    /// correspondientes.
    fn is_enabled(&self) -> bool;
}

impl Enableable for BrowserRule {
    /// Consulta si el elemento está habilitado para incluirlo en las operaciones
    /// correspondientes.
    fn is_enabled(&self) -> bool {
        self.enabled
    }
}

impl Enableable for AppRule {
    /// Consulta si el elemento está habilitado para incluirlo en las operaciones
    /// correspondientes.
    fn is_enabled(&self) -> bool {
        self.enabled
    }
}

impl Enableable for CustomRule {
    /// Consulta si el elemento está habilitado para incluirlo en las operaciones
    /// correspondientes.
    fn is_enabled(&self) -> bool {
        self.enabled
    }
}

impl Enableable for SystemRule {
    /// Consulta si el elemento está habilitado para incluirlo en las operaciones
    /// correspondientes.
    fn is_enabled(&self) -> bool {
        self.enabled
    }
}

pub struct Storage {
    config_dir: PathBuf,
    settings: RwLock<AppSettings>,
    browser_rules: RwLock<Vec<BrowserRule>>,
    app_rules: RwLock<Vec<AppRule>>,
    custom_rules: RwLock<Vec<CustomRule>>,
    system_rules: RwLock<Vec<SystemRule>>,
    /// Se incrementa solo cuando un análisis previo ya no coincide con las reglas
    /// o los ajustes que deciden qué archivos se limpian.
    revision: AtomicU64,
    writes: std::sync::Mutex<()>,
    pending: std::sync::OnceLock<std::sync::mpsc::SyncSender<()>>,
}

impl Storage {
    /// Resuelve el directorio de datos del usuario para guardar los archivos persistentes de
    /// Magnífico.
    pub fn data_dir() -> PathBuf {
        Self::resolve_config_dir(dirs::home_dir().as_deref(), Path::new("."))
    }

    /// Inicializa el estado y las dependencias de este componente para gestionar el
    /// almacenamiento de preferencias y reglas.
    pub fn new() -> Self {
        let config_dir = Self::data_dir();

        if !crate::services::simulation::active() && !config_dir.exists() {
            if let Err(e) = fs::create_dir_all(&config_dir) {
                warn!("Failed to create config directory: {}", e);
            }
        }

        let storage = Self {
            config_dir: config_dir.clone(),
            settings: RwLock::new(AppSettings::default()),
            browser_rules: RwLock::new(BrowserRule::defaults()),
            app_rules: RwLock::new(AppRule::defaults()),
            custom_rules: RwLock::new(Vec::new()),
            system_rules: RwLock::new(SystemRule::defaults()),
            revision: AtomicU64::new(0),
            writes: Default::default(),
            pending: Default::default(),
        };

        storage.load_all_with_logging();
        crate::services::disk_scope::select(storage.get_settings().analysis_disk.as_deref());
        storage
    }

    /// Determina y prepara el directorio de configuración para centralizar la persistencia.
    fn resolve_config_dir(home: Option<&Path>, fallback_base: &Path) -> PathBuf {
        match home {
            Some(home) => home.join(".local/share").join(CONFIG_DIR_NAME),
            None => {
                warn!("Home directory not available; falling back to current directory .magnifico");
                fallback_base.join(".magnifico")
            }
        }
    }

    /// Carga preferencias y reglas al iniciar y registra los fallos para facilitar su
    /// diagnóstico.
    fn load_all_with_logging(&self) {
        if let Err(e) = self.load_settings() {
            Self::log_load_fallback("settings", &e);
        }
        if let Err(e) = self.load_browser_rules() {
            Self::log_load_fallback("browser rules", &e);
        }
        if let Err(e) = self.load_app_rules() {
            Self::log_load_fallback("application rules", &e);
        }
        if let Err(e) = self.load_custom_rules() {
            Self::log_load_fallback("custom rules", &e);
        }
        if let Err(e) = self.load_system_rules() {
            Self::log_load_fallback("system rules", &e);
        }
    }

    /// Registra el uso de valores de respaldo para hacer visible una carga de configuración
    /// fallida.
    fn log_load_fallback(context: &str, error: &StorageError) {
        if matches!(
            error,
            StorageError::ReadFile { source, .. }
                if source.kind() == std::io::ErrorKind::NotFound
        ) {
            debug!("No saved {context}; using defaults");
        } else {
            warn!("Could not load {context}; using defaults: {error}");
        }
    }

    /// Lee y deserializa un archivo en el estado compartido para recuperar datos persistidos.
    fn load_into<T: DeserializeOwned>(
        &self,
        path: &PathBuf,
        lock: &RwLock<T>,
        context: &str,
    ) -> StorageResult<()> {
        let data = fs::read_to_string(path).map_err(|e| StorageError::ReadFile {
            path: path.clone(),
            source: e,
        })?;

        let parsed: T = match serde_json::from_str(&data) {
            Ok(parsed) => parsed,
            Err(source) => {
                if !crate::services::simulation::active() {
                    let backup =
                        path.with_extension(format!("json.corrupt-{}", uuid::Uuid::new_v4()));
                    match fs::copy(path, &backup) {
                        Ok(_) => warn!(
                            "Preserved unreadable configuration {} as {}",
                            path.display(),
                            backup.display()
                        ),
                        Err(error) => warn!(
                            "Could not preserve unreadable configuration {}: {}",
                            path.display(),
                            error
                        ),
                    }
                }
                return Err(StorageError::ParseJson {
                    path: path.clone(),
                    source,
                });
            }
        };

        let mut guard = lock.write().map_err(|_| StorageError::LockPoisoned {
            context: context.to_string(),
        })?;
        *guard = parsed;

        debug!("Loaded {} from {:?}", context, path);
        Ok(())
    }

    /// Serializa el estado compartido en disco para conservarlo entre ejecuciones.
    fn save_from<T: Serialize>(
        &self,
        path: &PathBuf,
        lock: &RwLock<T>,
        context: &str,
    ) -> StorageResult<()> {
        if crate::services::simulation::active() {
            return Ok(());
        }
        // Tomar la instantánea dentro del turno de escritura impide publicar una versión anterior.
        let _turn = self.writes.lock().map_err(|_| StorageError::LockPoisoned {
            context: context.into(),
        })?;
        let guard = lock.read().map_err(|_| StorageError::LockPoisoned {
            context: context.to_string(),
        })?;

        let data = serde_json::to_string_pretty(&*guard)?;
        drop(guard);

        let parent = path.parent().ok_or_else(|| StorageError::WriteFile {
            path: path.clone(),
            source: std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "configuration path has no parent",
            ),
        })?;
        fs::create_dir_all(parent).map_err(|e| StorageError::WriteFile {
            path: path.clone(),
            source: e,
        })?;

        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("config.json");
        let temporary_path = parent.join(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));

        let write_result = (|| -> std::io::Result<()> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary_path)?;
            file.write_all(data.as_bytes())?;
            file.sync_all()?;
            fs::rename(&temporary_path, path)?;
            if let Ok(directory) = fs::File::open(parent) {
                let _ = directory.sync_all();
            }
            Ok(())
        })();

        if let Err(source) = write_result {
            let _ = fs::remove_file(&temporary_path);
            return Err(StorageError::WriteFile {
                path: path.clone(),
                source,
            });
        }

        debug!("Saved {} to {:?}", context, path);
        Ok(())
    }

    /// Obtiene una copia bajo bloqueo para consultar el estado sin exponer la sincronización
    /// interna.
    fn get_clone<T: Clone>(&self, lock: &RwLock<T>, context: &str) -> StorageResult<T> {
        lock.read()
            .map(|guard| guard.clone())
            .map_err(|_| StorageError::LockPoisoned {
                context: context.to_string(),
            })
    }

    /// Modifica y guarda el estado bajo su mecanismo de sincronización para coordinar escritura
    /// y revisión.
    fn update_and_save<T: Serialize + Clone, F>(
        &self,
        lock: &RwLock<T>,
        path: &PathBuf,
        context: &str,
        updater: F,
        affects_scan: impl FnOnce(&T, &T) -> bool,
    ) -> StorageResult<()>
    where
        F: FnOnce(&mut T),
    {
        {
            let mut guard = lock.write().map_err(|_| StorageError::LockPoisoned {
                context: context.to_string(),
            })?;
            let before = guard.clone();
            updater(&mut guard);
            if affects_scan(&before, &guard) {
                self.revision.fetch_add(1, Ordering::SeqCst);
            }
        }
        // Un fallo de escritura conserva el cambio en memoria. La interfaz ya lo
        // mostró, así que revertirlo haría que la aplicación actuara sobre una
        // elección que el usuario acaba de deshacer (por ejemplo, limpiar cookies
        // después de desactivarlas).
        self.save_from(path, lock, context)
    }

    /// Devuelve la revisión de las reglas para detectar resultados de análisis obsoletos.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    /// Cuenta los elementos habilitados para resumir cuántas reglas están activas.
    fn count_enabled<T: Enableable>(&self, lock: &RwLock<Vec<T>>, context: &str) -> usize {
        lock.read()
            .map(|guard| guard.iter().filter(|r| r.is_enabled()).count())
            .unwrap_or_else(|e| {
                error!("Lock poisoned while counting {}: {}", context, e);
                0
            })
    }

    /// Construye la ruta del archivo de las preferencias para centralizar su ubicación.
    fn settings_path(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    /// Carga las preferencias desde disco para restaurar el estado persistido.
    fn load_settings(&self) -> StorageResult<()> {
        self.load_into(&self.settings_path(), &self.settings, "settings")
    }

    /// Guarda las preferencias en disco para conservar los cambios entre ejecuciones.
    pub fn save_settings(&self) -> StorageResult<()> {
        self.save_from(&self.settings_path(), &self.settings, "settings")
    }

    /// Devuelve una copia de las preferencias para consultar el estado compartido.
    pub fn get_settings(&self) -> AppSettings {
        let mut settings = self
            .get_clone(&self.settings, "settings")
            .unwrap_or_else(|e| {
                error!("Failed to read settings: {}", e);
                AppSettings::default()
            });
        settings.clamp_values();
        settings
    }

    /// Actualiza y guarda las preferencias para aplicar los cambios y mantener su persistencia.
    pub fn update_settings<F>(&self, f: F) -> StorageResult<()>
    where
        F: FnOnce(&mut AppSettings),
    {
        self.edit_settings(f)?;
        self.save_settings()
    }

    /// Actualiza la memoria de inmediato y agrupa los cambios rápidos antes de sincronizar el disco.
    pub fn queue_settings(
        self: &std::sync::Arc<Self>,
        f: impl FnOnce(&mut AppSettings),
    ) -> StorageResult<()> {
        self.edit_settings(f)?;
        let sender = self.pending.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            let weak = std::sync::Arc::downgrade(self);
            std::thread::spawn(move || {
                while rx.recv().is_ok() {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    let _ = rx.try_recv();
                    let Some(storage) = weak.upgrade() else { break };
                    if let Err(e) = storage.save_settings() {
                        error!("Failed to save settings: {e}");
                    }
                }
            });
            tx
        });
        if matches!(
            sender.try_send(()),
            Err(std::sync::mpsc::TrySendError::Disconnected(_))
        ) {
            return self.save_settings();
        }
        Ok(())
    }

    pub fn flush_settings(&self) -> StorageResult<()> {
        if self.pending.get().is_some() {
            self.save_settings()?;
        }
        Ok(())
    }

    fn edit_settings(&self, f: impl FnOnce(&mut AppSettings)) -> StorageResult<()> {
        let mut after = self
            .settings
            .write()
            .map_err(|_| StorageError::LockPoisoned {
                context: "settings".into(),
            })?;
        let mut before = after.clone();
        f(&mut after);
        after.clamp_values();
        before.clamp_values();
        if before.application_log_cleanup_enabled != after.application_log_cleanup_enabled
            || before.system_journal_cleanup_enabled != after.system_journal_cleanup_enabled
            || before.log_retention_days != after.log_retention_days
            || before.inactive_projects_enabled != after.inactive_projects_enabled
            || before.inactive_project_days != after.inactive_project_days
            || before.pin_recent_days != after.pin_recent_days
            || before.project_folders != after.project_folders
            || before.analysis_disk != after.analysis_disk
        {
            self.revision.fetch_add(1, Ordering::SeqCst);
        }
        Ok(())
    }

    /// Construye la ruta del archivo de las reglas de navegadores para centralizar su
    /// ubicación.
    fn browser_rules_path(&self) -> PathBuf {
        self.config_dir.join("browser_rules.json")
    }

    /// Carga las reglas de navegadores desde disco para restaurar el estado persistido.
    fn load_browser_rules(&self) -> StorageResult<()> {
        self.load_into(
            &self.browser_rules_path(),
            &self.browser_rules,
            "browser_rules",
        )?;

        // Concilia las reglas guardadas con el catálogo actual de navegadores y
        // tipos de datos, para que las actualizaciones incorporen nuevas opciones
        // de limpieza sin descartar las elecciones previas. Las reglas de
        // navegadores que ya no se detectan se desactivan.
        let installed: std::collections::HashSet<BrowserType> = BrowserType::all()
            .iter()
            .copied()
            .filter(BrowserType::is_installed)
            .collect();
        let defaults = BrowserRule::defaults();
        let mut changed = false;

        {
            let mut rules = self
                .browser_rules
                .write()
                .map_err(|_| StorageError::LockPoisoned {
                    context: "browser_rules".to_string(),
                })?;

            for rule in rules.iter_mut() {
                if rule.enabled && !installed.contains(&rule.browser) {
                    rule.enabled = false;
                    changed = true;
                }
            }

            for default_rule in defaults {
                let exists = rules.iter().any(|rule| {
                    rule.browser == default_rule.browser && rule.data_type == default_rule.data_type
                });
                if !exists {
                    rules.push(default_rule);
                    changed = true;
                }
            }
        }

        if changed {
            self.save_browser_rules()?;
        }

        Ok(())
    }

    /// Guarda las reglas de navegadores en disco para conservar los cambios entre ejecuciones.
    pub fn save_browser_rules(&self) -> StorageResult<()> {
        self.save_from(
            &self.browser_rules_path(),
            &self.browser_rules,
            "browser_rules",
        )
    }

    /// Devuelve una copia de las reglas de navegadores para consultar el estado compartido.
    pub fn get_browser_rules(&self) -> Vec<BrowserRule> {
        self.get_clone(&self.browser_rules, "browser_rules")
            .unwrap_or_else(|e| {
                error!("Failed to read browser rules: {}", e);
                BrowserRule::defaults()
            })
    }

    /// Actualiza y guarda las reglas de navegadores para aplicar los cambios y mantener su
    /// persistencia.
    pub fn update_browser_rules<F>(&self, f: F) -> StorageResult<()>
    where
        F: FnOnce(&mut Vec<BrowserRule>),
    {
        self.update_and_save(
            &self.browser_rules,
            &self.browser_rules_path(),
            "browser_rules",
            f,
            PartialEq::ne,
        )
    }

    /// Construye la ruta del archivo de las reglas de aplicaciones para centralizar su
    /// ubicación.
    fn app_rules_path(&self) -> PathBuf {
        self.config_dir.join("app_rules.json")
    }

    /// Carga las reglas de aplicaciones desde disco para restaurar el estado persistido.
    fn load_app_rules(&self) -> StorageResult<()> {
        self.load_into(&self.app_rules_path(), &self.app_rules, "app_rules")?;
        // Las reglas integradas añadidas en una versión más reciente aparecen desactivadas.
        if let Ok(mut rules) = self.app_rules.write() {
            for rule in AppRule::defaults() {
                if !rules.iter().any(|r| r.builtin && r.path == rule.path) {
                    rules.push(rule);
                }
            }
        }
        Ok(())
    }

    /// Guarda las reglas de aplicaciones en disco para conservar los cambios entre ejecuciones.
    pub fn save_app_rules(&self) -> StorageResult<()> {
        self.save_from(&self.app_rules_path(), &self.app_rules, "app_rules")
    }

    /// Devuelve una copia de las reglas de aplicaciones para consultar el estado compartido.
    pub fn get_app_rules(&self) -> Vec<AppRule> {
        self.get_clone(&self.app_rules, "app_rules")
            .unwrap_or_else(|e| {
                error!("Failed to read app rules: {}", e);
                AppRule::defaults()
            })
    }

    /// Actualiza y guarda las reglas de aplicaciones para aplicar los cambios y mantener su
    /// persistencia.
    pub fn update_app_rules<F>(&self, f: F) -> StorageResult<()>
    where
        F: FnOnce(&mut Vec<AppRule>),
    {
        self.update_and_save(
            &self.app_rules,
            &self.app_rules_path(),
            "app_rules",
            f,
            PartialEq::ne,
        )
    }

    /// Construye la ruta del archivo de las reglas personalizadas para centralizar su
    /// ubicación.
    fn custom_rules_path(&self) -> PathBuf {
        self.config_dir.join("custom_rules.json")
    }

    /// Carga las reglas personalizadas desde disco para restaurar el estado persistido.
    fn load_custom_rules(&self) -> StorageResult<()> {
        self.load_into(
            &self.custom_rules_path(),
            &self.custom_rules,
            "custom_rules",
        )
    }

    /// Guarda las reglas personalizadas en disco para conservar los cambios entre ejecuciones.
    pub fn save_custom_rules(&self) -> StorageResult<()> {
        self.save_from(
            &self.custom_rules_path(),
            &self.custom_rules,
            "custom_rules",
        )
    }

    /// Devuelve una copia de las reglas personalizadas para consultar el estado compartido.
    pub fn get_custom_rules(&self) -> Vec<CustomRule> {
        self.get_clone(&self.custom_rules, "custom_rules")
            .unwrap_or_else(|e| {
                error!("Failed to read custom rules: {}", e);
                Vec::new()
            })
    }

    /// Actualiza y guarda las reglas personalizadas para aplicar los cambios y mantener su
    /// persistencia.
    pub fn update_custom_rules<F>(&self, f: F) -> StorageResult<()>
    where
        F: FnOnce(&mut Vec<CustomRule>),
    {
        self.update_and_save(
            &self.custom_rules,
            &self.custom_rules_path(),
            "custom_rules",
            f,
            PartialEq::ne,
        )
    }

    /// Construye la ruta del archivo de las reglas del sistema para centralizar su ubicación.
    fn system_rules_path(&self) -> PathBuf {
        self.config_dir.join("system_rules.json")
    }

    /// Carga las reglas del sistema desde disco para restaurar el estado persistido.
    fn load_system_rules(&self) -> StorageResult<()> {
        self.load_into(
            &self.system_rules_path(),
            &self.system_rules,
            "system_rules",
        )
    }

    /// Guarda las reglas del sistema en disco para conservar los cambios entre ejecuciones.
    pub fn save_system_rules(&self) -> StorageResult<()> {
        self.save_from(
            &self.system_rules_path(),
            &self.system_rules,
            "system_rules",
        )
    }

    /// Devuelve una copia de las reglas del sistema para consultar el estado compartido.
    pub fn get_system_rules(&self) -> Vec<SystemRule> {
        self.get_clone(&self.system_rules, "system_rules")
            .unwrap_or_else(|e| {
                error!("Failed to read system rules: {}", e);
                SystemRule::defaults()
            })
    }

    /// Actualiza y guarda las reglas del sistema para aplicar los cambios y mantener su
    /// persistencia.
    pub fn update_system_rules<F>(&self, f: F) -> StorageResult<()>
    where
        F: FnOnce(&mut Vec<SystemRule>),
    {
        self.update_and_save(
            &self.system_rules,
            &self.system_rules_path(),
            "system_rules",
            f,
            PartialEq::ne,
        )
    }

    /// Suma las reglas habilitadas de cada categoría para informar del alcance configurado.
    pub fn count_enabled_rules(&self) -> usize {
        let settings = self.get_settings();
        self.count_enabled(&self.browser_rules, "browser_rules")
            + self.count_enabled(&self.app_rules, "app_rules")
            + self.count_enabled(&self.custom_rules, "custom_rules")
            + self.count_enabled(&self.system_rules, "system_rules")
            + usize::from(settings.application_log_cleanup_enabled)
            + usize::from(settings.system_journal_cleanup_enabled)
    }

    /// Expone el directorio de configuración para localizar los archivos persistidos.
    pub fn config_dir(&self) -> &PathBuf {
        &self.config_dir
    }
}

impl Default for Storage {
    /// Construye los valores iniciales de este tipo para disponer de una configuración de
    /// referencia en el almacenamiento de preferencias y reglas.
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tempfile::TempDir;

    /// Crea almacenamiento en un directorio temporal para aislar las pruebas de los datos del
    /// usuario.
    fn create_test_storage() -> (Storage, TempDir) {
        let temp_dir = TempDir::new().unwrap();
        let storage = Storage {
            config_dir: temp_dir.path().to_path_buf(),
            settings: RwLock::new(AppSettings::default()),
            browser_rules: RwLock::new(Vec::new()),
            app_rules: RwLock::new(Vec::new()),
            custom_rules: RwLock::new(Vec::new()),
            system_rules: RwLock::new(Vec::new()),
            revision: AtomicU64::new(0),
            writes: Default::default(),
            pending: Default::default(),
        };
        (storage, temp_dir)
    }

    /// Verifica que un fallo de guardado conserva el cambio en memoria y aumenta su revisión.
    #[test]
    fn failed_save_keeps_the_change_and_bumps_revision() {
        let dir = TempDir::new().unwrap();
        // Un archivo donde debería estar el directorio de configuración hace que
        // todas las escrituras fallen.
        let blocked = dir.path().join("not-a-directory");
        fs::write(&blocked, b"").unwrap();
        let storage = Storage {
            config_dir: blocked,
            settings: RwLock::new(AppSettings::default()),
            browser_rules: RwLock::new(Vec::new()),
            app_rules: RwLock::new(Vec::new()),
            custom_rules: RwLock::new(Vec::new()),
            system_rules: RwLock::new(Vec::new()),
            revision: AtomicU64::new(0),
            writes: Default::default(),
            pending: Default::default(),
        };
        let before = storage.get_settings().application_log_cleanup_enabled;

        assert!(storage
            .update_settings(|s| s.application_log_cleanup_enabled = !before)
            .is_err());
        assert_eq!(
            storage.get_settings().application_log_cleanup_enabled,
            !before
        );
        assert_eq!(storage.revision(), 1);
    }

    /// Verifica que los cambios de registro y presentación no invalidan los análisis.
    #[test]
    fn cleanup_bookkeeping_and_presentation_do_not_invalidate_scans() {
        let (storage, _dir) = create_test_storage();
        storage
            .update_settings(|s| {
                s.last_cleanup = Some(chrono::Utc::now());
                s.last_scheduled_cleanup = Some(chrono::Utc::now());
                s.window_size = Some((1000, 700));
                s.window_blur = !s.window_blur;
                s.color_scheme = crate::models::ColorScheme::Dark;
                s.language = crate::models::AppLanguage::Spanish;
                s.verbose_logging = true;
                s.scheduled_cleanup_enabled = true;
                s.mark_schedule_changed();
                s.max_files_per_operation = 5000;
                s.max_size_per_operation = 1024 * 1024;
                s.removal_method = crate::models::RemovalMethod::Trash;
                s.secure_browser_data = false;
            })
            .unwrap();
        assert_eq!(storage.revision(), 0);
        let saved: AppSettings =
            serde_json::from_str(&fs::read_to_string(storage.settings_path()).unwrap()).unwrap();
        assert!(saved.last_cleanup.is_some());
        assert!(saved.last_scheduled_cleanup.is_some());
        assert_eq!(saved.window_size, Some((1000, 700)));
    }

    /// Verifica que solo los ajustes que alteran el análisis invalidan sus resultados.
    #[test]
    fn only_changed_scan_settings_invalidate_results() {
        let changes: [fn(&mut AppSettings); 7] = [
            |s| s.application_log_cleanup_enabled = !s.application_log_cleanup_enabled,
            |s| s.system_journal_cleanup_enabled = !s.system_journal_cleanup_enabled,
            |s| s.log_retention_days += 1,
            |s| s.inactive_projects_enabled = !s.inactive_projects_enabled,
            |s| s.inactive_project_days += 1,
            |s| s.pin_recent_days += 1,
            |s| {
                s.project_folders
                    .push(PathBuf::from("/tmp/another-project-root"))
            },
        ];
        let (storage, _dir) = create_test_storage();
        for (index, change) in changes.into_iter().enumerate() {
            storage.update_settings(change).unwrap();
            assert_eq!(storage.revision(), index as u64 + 1);
            storage.update_settings(|_| {}).unwrap();
            assert_eq!(storage.revision(), index as u64 + 1);
        }
    }

    /// Verifica que registrar una limpieza no invalida ajustes antiguos ya normalizados.
    #[test]
    fn recording_cleanup_does_not_invalidate_clamped_legacy_settings() {
        let (storage, _dir) = create_test_storage();
        {
            let mut settings = storage.settings.write().unwrap();
            settings.log_retention_days = 0;
            settings.pin_recent_days = 0;
            settings.inactive_project_days = 0;
        }
        storage
            .update_settings(|s| s.last_cleanup = Some(chrono::Utc::now()))
            .unwrap();
        assert_eq!(storage.revision(), 0);
        assert_eq!(storage.get_settings().log_retention_days, 1);
    }

    /// Verifica que guardar reglas sin cambios no invalida los resultados.
    #[test]
    fn unchanged_rules_do_not_invalidate_results() {
        let (storage, _dir) = create_test_storage();
        storage.update_browser_rules(|_| {}).unwrap();
        storage.update_app_rules(|_| {}).unwrap();
        storage.update_custom_rules(|_| {}).unwrap();
        storage.update_system_rules(|_| {}).unwrap();
        assert_eq!(storage.revision(), 0);
        storage
            .update_system_rules(|rules| rules.push(SystemRule::defaults().remove(0)))
            .unwrap();
        assert_eq!(storage.revision(), 1);
        storage.update_system_rules(|_| {}).unwrap();
        assert_eq!(storage.revision(), 1);
        storage
            .update_system_rules(|rules| rules[0].enabled = !rules[0].enabled)
            .unwrap();
        assert_eq!(storage.revision(), 2);
    }

    /// Verifica que las preferencias se recuperan después de guardarlas.
    #[test]
    fn test_settings_roundtrip() {
        let (storage, _dir) = create_test_storage();

        storage
            .update_settings(|s| {
                s.max_files_per_operation = 5000;
            })
            .unwrap();

        let settings = storage.get_settings();
        assert_eq!(settings.max_files_per_operation, 5000);
        let entries: Vec<_> = fs::read_dir(storage.config_dir())
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert!(entries
            .iter()
            .all(|entry| !entry.file_name().to_string_lossy().ends_with(".tmp")));
    }

    /// Verifica que la configuración dañada se conserva para poder recuperarla.
    #[test]
    fn corrupt_configuration_is_preserved_for_recovery() {
        let (storage, _dir) = create_test_storage();
        fs::write(storage.settings_path(), "{truncated").unwrap();

        assert!(storage.load_settings().is_err());
        let backups: Vec<_> = fs::read_dir(storage.config_dir())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("settings.json.corrupt-")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(fs::read_to_string(backups[0].path()).unwrap(), "{truncated");
    }

    /// Verifica que las reglas personalizadas pueden crearse, consultarse, modificarse y
    /// eliminarse.
    #[test]
    fn test_custom_rules_crud() {
        let (storage, _dir) = create_test_storage();

        storage
            .update_custom_rules(|rules| {
                rules.push(CustomRule::new("Test Rule", "/tmp/test"));
            })
            .unwrap();

        let rules = storage.get_custom_rules();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].name, "Test Rule");

        let rule_id = rules[0].id;
        storage
            .update_custom_rules(|rules| {
                if let Some(rule) = rules.iter_mut().find(|r| r.id == rule_id) {
                    rule.enabled = true;
                }
            })
            .unwrap();

        assert_eq!(storage.count_enabled_rules(), 1);

        storage
            .update_custom_rules(|rules| {
                rules.retain(|r| r.id != rule_id);
            })
            .unwrap();

        assert!(storage.get_custom_rules().is_empty());
    }

    /// Verifica que el almacenamiento restaura los datos guardados en disco.
    #[test]
    fn test_load_from_disk() {
        let (storage, dir) = create_test_storage();

        storage
            .update_settings(|s| {
                s.verbose_logging = true;
            })
            .unwrap();

        let storage2 = Storage {
            config_dir: dir.path().to_path_buf(),
            settings: RwLock::new(AppSettings::default()),
            browser_rules: RwLock::new(Vec::new()),
            app_rules: RwLock::new(Vec::new()),
            custom_rules: RwLock::new(Vec::new()),
            system_rules: RwLock::new(Vec::new()),
            revision: AtomicU64::new(0),
            writes: Default::default(),
            pending: Default::default(),
        };
        storage2.load_all_with_logging();

        let settings = storage2.get_settings();
        assert!(settings.verbose_logging);
    }

    /// Verifica que el resumen cuenta únicamente las reglas habilitadas.
    #[test]
    fn test_count_enabled_rules() {
        let (storage, _dir) = create_test_storage();

        storage
            .update_browser_rules(|rules| {
                rules.push(BrowserRule::defaults().into_iter().next().unwrap());
                if let Some(r) = rules.first_mut() {
                    r.enabled = true;
                }
            })
            .unwrap();

        storage
            .update_app_rules(|rules| {
                rules.push(AppRule::defaults().into_iter().next().unwrap());
                if let Some(r) = rules.first_mut() {
                    r.enabled = true;
                }
            })
            .unwrap();

        assert_eq!(storage.count_enabled_rules(), 2);
    }

    /// Verifica que los accesos concurrentes al almacenamiento mantienen su consistencia.
    #[test]
    fn test_concurrent_access() {
        let (storage, _dir) = create_test_storage();
        let storage = Arc::new(storage);

        let handles: Vec<_> = (0..10)
            .map(|i| {
                let storage = Arc::clone(&storage);
                std::thread::spawn(move || {
                    storage
                        .update_custom_rules(|rules| {
                            rules.push(CustomRule::new(format!("Rule {}", i), "/tmp"));
                        })
                        .unwrap();
                })
            })
            .collect();

        for handle in handles {
            handle.join().unwrap();
        }

        assert_eq!(storage.get_custom_rules().len(), 10);
    }

    /// Verifica que la configuración se ubica bajo el directorio de datos del usuario.
    #[test]
    fn config_dir_lives_under_the_home_data_folder() {
        let home = Path::new("/home/user");
        assert_eq!(
            Storage::resolve_config_dir(Some(home), home),
            PathBuf::from("/home/user/.local/share/magnifico")
        );
        assert_eq!(
            Storage::resolve_config_dir(None, Path::new("/work")),
            PathBuf::from("/work/.magnifico")
        );
    }

    #[test]
    fn queued_edits_flush_the_latest_settings() {
        let (storage, _dir) = create_test_storage();
        let storage = Arc::new(storage);
        for i in 0..40 {
            storage
                .queue_settings(|s| s.keep_in_tray = i % 2 == 0)
                .unwrap();
        }
        storage.flush_settings().unwrap();
        let saved: AppSettings =
            serde_json::from_slice(&fs::read(storage.settings_path()).unwrap()).unwrap();
        assert!(!saved.keep_in_tray);
    }
}
