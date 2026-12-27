//! Modo de prueba fijado al arrancar. Ningún control puede cambiar a borrado real.
use super::{trash_store, CleanProgress, TrashResult, TrashTarget};
use crate::models::RemovalMethod;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    OnceLock,
};

static PROFILE: AtomicU32 = AtomicU32::new(0);
pub fn active() -> bool {
    static ACTIVE: OnceLock<bool> = OnceLock::new();
    *ACTIVE.get_or_init(|| std::env::var_os("MAGNIFICO_SIM").is_some())
}
pub fn profile() -> u32 {
    PROFILE.load(Ordering::Relaxed)
}
pub fn set_profile(value: u32) {
    PROFILE.store(value, Ordering::Relaxed);
}

/// Espera una vez por operación en el trabajador, nunca en el hilo de GTK.
/// Las operaciones agrupadas comparten el mismo reloj y señal de cancelación.
pub fn prepare(progress: Option<&CleanProgress>) -> Result<(), String> {
    let mode = profile();
    let Some(p) = progress else {
        return command().map(|_| ());
    };
    if !p.simulated.swap(true, Ordering::Relaxed) {
        let steps: usize = match mode {
            1 => 0,
            2 => 200,
            _ => 60,
        };
        for step in 0..steps {
            if p.cancelled.load(Ordering::Relaxed) {
                break;
            }
            if step >= 16 && mode != 3 {
                p.simulated_percent
                    .store((step - 15) * 100 / (steps - 16), Ordering::Relaxed);
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
    if p.cancelled.load(Ordering::Relaxed) {
        return Err(crate::i18n::tr("Cleaning cancelled."));
    }
    command().map(|_| ())
}

pub fn command() -> Result<String, String> {
    if profile() == 3 {
        Err("Error simulado".into())
    } else {
        Ok("Simulación".into())
    }
}

pub fn remove(
    targets: Vec<TrashTarget>,
    method: RemovalMethod,
    progress: Option<&CleanProgress>,
) -> TrashResult {
    let mut result = TrashResult::default();
    if targets.is_empty() {
        return result;
    }
    if let Err(reason) = prepare(progress) {
        result.failed.push((targets[0].path.clone(), reason));
        return result;
    }
    for target in targets {
        if progress.is_some_and(|p| p.cancelled.load(Ordering::Relaxed)) {
            break;
        }
        if method == RemovalMethod::Trash {
            trash_store::simulate_move(&target.path, target.size);
        } else {
            result.deleted_bytes += target.size;
        }
        if let Some(p) = progress {
            p.bytes_done.fetch_add(target.size, Ordering::Relaxed);
            p.files_done.fetch_add(1, Ordering::Relaxed);
        }
        result.moved.push((target.path, target.size));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{FileEntry, ScanResult};
    use crate::services::{
        self,
        app_uninstall::{InstalledApp, Removal},
        CleanOptions, Cleaner,
    };
    use std::{fs, sync::atomic::AtomicBool};

    /// Un proceso aislado evita que el modo virtual afecte las pruebas del borrado real.
    #[test]
    fn virtual_operations_preserve_originals() {
        if std::env::var_os("MAGNIFICO_SIM_FIXTURE").is_none() {
            let dir = tempfile::tempdir().unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .env("MAGNIFICO_SIM", "1")
                .env("MAGNIFICO_SIM_FIXTURE", "1")
                .env("HOME", dir.path())
                .env("XDG_DATA_HOME", dir.path().join("data"))
                .args([
                    "--exact",
                    "services::simulation::tests::virtual_operations_preserve_originals",
                    "--nocapture",
                ])
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        assert!(active());
        set_profile(1);
        let d = tempfile::tempdir().unwrap();
        // Si se ejecutase la orden se crearía un marcador en la carpeta temporal.
        let marker = d.path().join("unexpected");
        let task = services::clean_sources::CommandCleanup {
            program: "touch".into(),
            args: vec![marker.to_string_lossy().into_owned()],
            admin: false,
            kernels: false,
        };
        assert_eq!(
            services::clean_sources::run_command(&task).unwrap(),
            "Simulación"
        );
        assert!(!marker.exists());
        let storage = crate::storage::Storage::new();
        storage.save_settings().unwrap();
        assert!(!crate::storage::Storage::data_dir().exists());
        crate::autostart::set_enabled(true).unwrap();
        assert!(!crate::autostart::is_enabled());
        services::scan_cache::update(Default::default());
        assert!(services::scan_cache::snapshot().is_none());
        let path = d.path().join("original");
        fs::write(&path, b"intact").unwrap();
        let mut scan = ScanResult::new();
        scan.add_file(FileEntry::new(path.clone(), 6, false, false));
        let (found, _) =
            services::scan_large(d.path(), 1, &Default::default(), &AtomicBool::new(false));
        let target = found[0].trash_target();
        for method in [
            RemovalMethod::Permanent,
            RemovalMethod::Secure,
            RemovalMethod::Trash,
        ] {
            let cleaner = Cleaner::with_options(CleanOptions {
                removal_method: method,
                ..Default::default()
            });
            assert_eq!(cleaner.clean(&scan).bytes_freed, 6);
            let result = services::remove_with_progress(
                d.path(),
                std::slice::from_ref(&target),
                method,
                None,
            );
            assert_eq!(result.bytes_moved(), 6);
            assert_eq!(fs::read(&path).unwrap(), b"intact");
        }
        let app = InstalledApp {
            id: "simulation-fixture".into(),
            name: "test".into(),
            icon: None,
            bytes: 25,
            data_bytes: 0,
            removal: Removal::Snap("magnifico-sim-fixture".into()),
            targets: vec![],
            data_targets: vec![],
        };
        let result = services::app_uninstall::uninstall_with_progress(
            d.path(),
            &app,
            false,
            RemovalMethod::Permanent,
            None,
        )
        .unwrap();
        assert_eq!(result.update.uninstalled, vec![app.id]);
        let entries = trash_store::entries().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(
            trash_store::empty(&entries[..1], &CleanProgress::default()).bytes,
            6
        );
        assert_eq!(trash_store::virtual_stats(), (1, 6));
        set_profile(3);
        assert!(!services::remove_with_progress(
            d.path(),
            std::slice::from_ref(&target),
            RemovalMethod::Trash,
            None
        )
        .failed
        .is_empty());
        assert!(trash_store::empty(&entries, &CleanProgress::default())
            .removed
            .is_empty());
        set_profile(2);
        let progress = CleanProgress::default();
        let cancelled = progress.cancelled.clone();
        let cancel = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            cancelled.store(true, Ordering::Relaxed);
        });
        let result = services::remove_with_progress(
            d.path(),
            &[target],
            RemovalMethod::Trash,
            Some(&progress),
        );
        cancel.join().unwrap();
        assert!(result.moved.is_empty());
        assert_eq!(trash_store::virtual_stats(), (1, 6));
        trash_store::reset_virtual();
        assert!(trash_store::entries().unwrap().is_empty());
        assert_eq!(fs::read(&path).unwrap(), b"intact");
    }
}
