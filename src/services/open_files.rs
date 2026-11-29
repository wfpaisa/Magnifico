//! Encuentra archivos que un programa en ejecución tiene abiertos, para que la limpieza los
//! deje tranquilos. Borrar un archivo mientras un programa lo está escribiendo (un compilador,
//! una base de datos, una descarga) puede romper ese programa o perder su trabajo.

use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;

/// Reúne las identidades de archivos abiertos por procesos para evitar limpiar datos que siguen
/// en uso.
pub fn open_file_ids() -> HashSet<(u64, u64)> {
    let own_pid = std::process::id().to_string();
    let mut ids = HashSet::new();

    let Ok(processes) = fs::read_dir("/proc") else {
        return ids;
    };
    for process in processes.flatten() {
        let name = process.file_name();
        let Some(pid) = name.to_str() else { continue };
        if !pid.bytes().all(|b| b.is_ascii_digit()) || pid == own_pid {
            continue;
        }
        let Ok(fds) = fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            // metadata() sigue el enlace del fd hasta el propio archivo abierto.
            if let Ok(meta) = fs::metadata(fd.path()) {
                if meta.file_type().is_file() {
                    ids.insert((meta.dev(), meta.ino()));
                }
            }
        }
    }
    ids
}

/// Obtiene las rutas utilizadas por procesos para protegerlas durante la limpieza.
pub fn busy_paths() -> Vec<std::path::PathBuf> {
    collect_busy_paths(false)
}

/// Recoge los directorios de trabajo activos para no retirar artefactos de proyectos en uso.
pub fn working_paths() -> Vec<std::path::PathBuf> {
    collect_busy_paths(true)
}

const FILE_MANAGERS: [&str; 7] = [
    "nautilus",
    "nemo",
    "caja",
    "dolphin",
    "thunar",
    "pcmanfm",
    "pcmanfm-qt",
];

/// Recorre la información de procesos para reunir ubicaciones ocupadas en una sola consulta.
fn collect_busy_paths(skip_file_managers: bool) -> Vec<std::path::PathBuf> {
    let own_pid = std::process::id().to_string();
    let mut paths = Vec::new();
    let Ok(processes) = fs::read_dir("/proc") else {
        return paths;
    };
    for process in processes.flatten() {
        let name = process.file_name();
        let Some(pid) = name.to_str() else { continue };
        if !pid.bytes().all(|b| b.is_ascii_digit()) || pid == own_pid {
            continue;
        }
        if let Ok(cwd) = fs::read_link(process.path().join("cwd")) {
            paths.push(cwd);
        }
        // Solo se ignoran las carpetas abiertas de un gestor de archivos, nunca sus archivos.
        let file_manager = skip_file_managers
            && fs::read_to_string(process.path().join("comm"))
                .is_ok_and(|comm| FILE_MANAGERS.contains(&comm.trim()));
        let Ok(fds) = fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            if let Ok(target) = fs::read_link(fd.path()) {
                if target.is_absolute() {
                    if file_manager && target.is_dir() {
                        continue;
                    }
                    paths.push(target);
                }
            }
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::process::Command;
    use tempfile::TempDir;

    /// Verifica que se detectan archivos que otro proceso mantiene abiertos.
    #[test]
    fn finds_a_file_held_open_by_another_process() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("held");
        fs::write(&path, b"x").unwrap();
        let meta = fs::metadata(&path).unwrap();

        // `sleep` hereda el archivo como su stdin y lo mantiene abierto.
        let mut child = Command::new("sleep")
            .arg("5")
            .stdin(File::open(&path).unwrap())
            .spawn()
            .unwrap();
        let ids = open_file_ids();
        child.kill().ok();
        child.wait().ok();

        assert!(ids.contains(&(meta.dev(), meta.ino())));
    }
}
