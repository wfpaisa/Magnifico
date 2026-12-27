//! Encuentra espacio retenido: archivos que ya se borraron pero que un programa sigue teniendo
//! abiertos. Linux no libera ese espacio hasta que el programa los suelta, y como ya no están
//! en ninguna carpeta, el análisis de carpetas no los puede ver.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// Tamaño desde el que un archivo retenido vale la pena mostrarlo.
pub const MIN_HELD_SIZE: u64 = 100 * 1024 * 1024;

const DELETED_SUFFIX: &str = " (deleted)";

/// Un archivo borrado que sigue ocupando disco porque algún programa lo tiene abierto.
#[derive(Debug, Clone)]
pub struct HeldFile {
    /// Ruta que tenía antes de borrarse.
    pub path: PathBuf,
    /// Espacio que ocupa en disco.
    pub size: u64,
    /// Programas que lo tienen abierto, sin repetir.
    pub programs: Vec<String>,
    /// Procesos que lo tienen abierto.
    pub pids: Vec<u32>,
    /// Descriptor en /proc por el que se puede vaciar.
    handle: PathBuf,
    id: (u64, u64),
}

/// Busca archivos borrados y abiertos de al menos `min_size`, del más grande al más pequeño.
pub fn held_files(min_size: u64) -> Vec<HeldFile> {
    let own_pid = std::process::id();
    let mut found: BTreeMap<(u64, u64), HeldFile> = BTreeMap::new();
    let Ok(processes) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    for process in processes.flatten() {
        let Some(pid) = process
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        if pid == own_pid {
            continue;
        }
        let Ok(fds) = fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        let mut program = None;
        for fd in fds.flatten() {
            let handle = fd.path();
            let Ok(target) = fs::read_link(&handle) else {
                continue;
            };
            let Some(path) = deleted_path(&target) else {
                continue;
            };
            let Ok(meta) = fs::metadata(&handle) else {
                continue;
            };
            if !meta.is_file() || meta.nlink() != 0 {
                continue;
            }
            let size = meta.blocks() * 512;
            if size < min_size {
                continue;
            }
            let program = program
                .get_or_insert_with(|| {
                    fs::read_to_string(process.path().join("comm"))
                        .map(|comm| comm.trim().to_string())
                        .unwrap_or_default()
                })
                .clone();
            let id = (meta.dev(), meta.ino());
            let entry = found.entry(id).or_insert_with(|| HeldFile {
                path,
                size,
                programs: Vec::new(),
                pids: Vec::new(),
                handle,
                id,
            });
            if !program.is_empty() && !entry.programs.contains(&program) {
                entry.programs.push(program);
            }
            if !entry.pids.contains(&pid) {
                entry.pids.push(pid);
            }
        }
    }
    let mut files: Vec<_> = found.into_values().collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.size));
    files
}

/// Ruta original de un archivo borrado. Descarta memoria compartida y otros objetos que no
/// ocupan disco.
fn deleted_path(target: &Path) -> Option<PathBuf> {
    let text = target.to_str()?;
    let path = text.strip_suffix(DELETED_SUFFIX)?;
    let ignored = ["/memfd:", "/dev/", "/SYSV", "/proc/", "/run/"];
    if !path.starts_with('/') || ignored.iter().any(|prefix| path.starts_with(prefix)) {
        return None;
    }
    Some(PathBuf::from(path))
}

/// Vacía el archivo retenido para liberar su espacio ya. El programa lo sigue teniendo
/// abierto; si sigue escribiendo, vuelve a crecer.
pub fn empty(file: &HeldFile) -> io::Result<()> {
    if crate::services::simulation::active() {
        return Err(io::Error::other("Acción desactivada en simulación"));
    }
    let handle = fs::OpenOptions::new().write(true).open(&file.handle)?;
    let meta = handle.metadata()?;
    // El descriptor se pudo reutilizar para otro archivo desde que se buscó.
    if (meta.dev(), meta.ino()) != file.id || meta.nlink() != 0 {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "the deleted file is no longer open",
        ));
    }
    handle.set_len(0)
}

/// Pide a los programas que tienen el archivo abierto que se cierren, como al cerrar su
/// ventana. Al cerrarse, Linux libera el espacio.
pub fn close_programs(file: &HeldFile) -> io::Result<()> {
    if crate::services::simulation::active() {
        return Err(io::Error::other("Acción desactivada en simulación"));
    }
    let mut last_error = None;
    for pid in &file.pids {
        let Ok(pid) = libc::pid_t::try_from(*pid) else {
            continue;
        };
        // SAFETY: kill solo envía una señal; no toca memoria de este proceso.
        if unsafe { libc::kill(pid, libc::SIGTERM) } != 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::ESRCH) {
                last_error = Some(error);
            }
        }
    }
    last_error.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;
    use std::process::Command;
    use tempfile::TempDir;

    #[test]
    fn deleted_paths_skip_memory_objects() {
        assert_eq!(
            deleted_path(Path::new("/home/u/app.log (deleted)")),
            Some(PathBuf::from("/home/u/app.log"))
        );
        assert_eq!(deleted_path(Path::new("/home/u/app.log")), None);
        assert_eq!(deleted_path(Path::new("/memfd:wayland (deleted)")), None);
        assert_eq!(deleted_path(Path::new("/dev/shm/x (deleted)")), None);
        assert_eq!(deleted_path(Path::new("socket:[123]")), None);
    }

    /// Un archivo borrado que otro proceso tiene abierto aparece con su tamaño y se puede
    /// vaciar.
    #[test]
    fn finds_and_empties_a_deleted_file_still_open() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("big.log");
        let mut file = File::create(&path).unwrap();
        file.write_all(&vec![7_u8; 256 * 1024]).unwrap();
        file.sync_all().unwrap();
        drop(file);

        let mut child = Command::new("sleep")
            .arg("10")
            .stdin(File::open(&path).unwrap())
            .spawn()
            .unwrap();
        fs::remove_file(&path).unwrap();

        let held = held_files(1);
        let found = held.iter().find(|f| f.path == path).cloned();
        let emptied = found.as_ref().map(empty);
        let after = held_files(1).into_iter().any(|f| f.path == path);
        child.kill().ok();
        child.wait().ok();

        let found = found.expect("the deleted file should be found");
        assert!(found.size >= 256 * 1024);
        assert!(found.pids.contains(&child.id()));
        assert_eq!(found.programs, ["sleep"]);
        assert!(emptied.unwrap().is_ok());
        assert!(!after);
    }
}
