//! Borrado por sobrescritura y posterior desvinculación para archivos sensibles, además de
//! comprobaciones que indican cuánto puede garantizar realmente una sobrescritura en el disco
//! del usuario.
//!
//! Una sobrescritura reemplaza el contenido del archivo a través del mismo inodo, así que en
//! un sistema de archivos clásico in situ (ext4, xfs) sobre un disco magnético los datos
//! antiguos desaparecen. En SSD el desgaste nivelado de la unidad puede conservar los bloques
//! antiguos hasta el TRIM, y en sistemas de archivos copy-on-write (btrfs, zfs) los datos
//! nuevos van a bloques nuevos. El cifrado de disco completo es la única garantía real en esos
//! casos; la interfaz lo dice así en lugar de prometer que es «irrecuperable».

use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

const CHUNK: usize = 1024 * 1024;

/// Cómo se retiró el archivo mediante [`secure_delete_file`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecureOutcome {
    /// Contenido sobrescrito con datos aleatorios, truncado, renombrado y desvinculado.
    Overwritten,
    /// El archivo tiene otros enlaces duros: sobrescribir destruiría los datos
    /// bajo sus demás nombres, así que solo se retiró este nombre.
    UnlinkedOnlyHardLinked,
}

/// Comprueba que el inode abierto coincide con los metadatos revisados, sobrescribe con datos
/// aleatorios, trunca y desvincula. Cancelar detiene el lote antes del siguiente archivo y completa
/// la retirada para no conservar datos inutilizables.
pub fn secure_delete_file(
    path: &Path,
    expected: &fs::Metadata,
    cancelled: &AtomicBool,
) -> io::Result<SecureOutcome> {
    if crate::services::simulation::active() {
        return Err(io::Error::other("Simulación"));
    }
    if cancelled.load(Ordering::Relaxed) {
        return Err(io::Error::new(ErrorKind::Interrupted, "Cancelled"));
    }
    let mut file = OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(path)?;

    let opened = file.metadata()?;
    if opened.dev() != expected.dev()
        || opened.ino() != expected.ino()
        || opened.len() != expected.len()
        || opened.modified().ok() != expected.modified().ok()
    {
        return Err(io::Error::other("file changed after the safety check"));
    }
    if !opened.file_type().is_file() {
        return Err(io::Error::other(
            "not a regular file; secure deletion skipped",
        ));
    }

    if opened.nlink() > 1 {
        drop(file);
        fs::remove_file(path)?;
        return Ok(SecureOutcome::UnlinkedOnlyHardLinked);
    }

    // El cambio de nombre prueba los permisos antes de alterar el contenido.
    // Una vez iniciado el archivo, se termina la pasada incluso si se cancela el lote.
    let renamed = rename_to_random_name(path, opened.ino())?;
    let finish = || -> io::Result<()> {
        overwrite_with_random(&mut file, opened.len())?;
        file.sync_all()?;
        file.set_len(0)?;
        file.sync_all()?;
        drop(file);
        fs::remove_file(&renamed)?;
        sync_parent(&renamed);
        Ok(())
    };
    finish().map_err(|e| {
        io::Error::other(format!(
            "Content may be lost after secure deletion failed at {}: {e}",
            renamed.display()
        ))
    })?;
    Ok(SecureOutcome::Overwritten)
}

/// Reemplaza el contenido por bytes aleatorios para ejecutar la fase de sobrescritura del
/// borrado seguro.
fn overwrite_with_random(file: &mut File, len: u64) -> io::Result<()> {
    let mut buffer = vec![0u8; CHUNK];
    let mut remaining = len;
    while remaining > 0 {
        let n = remaining.min(CHUNK as u64) as usize;
        fill_random(&mut buffer[..n])?;
        file.write_all(&buffer[..n])?;
        remaining -= n as u64;
    }
    file.flush()
}

/// Llena el búfer con datos aleatorios para evitar reutilizar un patrón fijo de sobrescritura.
fn fill_random(buffer: &mut [u8]) -> io::Result<()> {
    let mut filled = 0;
    while filled < buffer.len() {
        // SAFETY: el puntero y la longitud describen la parte aún sin llenar de `buffer`.
        let n = unsafe {
            libc::getrandom(
                buffer[filled..].as_mut_ptr().cast(),
                buffer.len() - filled,
                0,
            )
        };
        if n < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == ErrorKind::Interrupted {
                continue;
            }
            return Err(error);
        }
        filled += n as usize;
    }
    Ok(())
}

/// Renombra dentro del mismo directorio con RENAME_NOREPLACE y confirma el inode para no
/// sustituir otro archivo ni retirar un objetivo cambiado.
fn rename_to_random_name(path: &Path, ino: u64) -> io::Result<PathBuf> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let from = CString::new(path.as_os_str().as_bytes())?;

    for _ in 0..8 {
        let mut bytes = [0u8; 12];
        fill_random(&mut bytes)?;
        let name: String = bytes.iter().map(|b| format!("{:02x}", b)).collect();
        let target = parent.join(format!(".magnifico-{}", name));
        let to = CString::new(target.as_os_str().as_bytes())?;

        // SAFETY: ambos argumentos son rutas válidas terminadas en NUL.
        let rc = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                from.as_ptr(),
                libc::AT_FDCWD,
                to.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        };
        if rc == 0 {
            let moved = fs::symlink_metadata(&target)?;
            if moved.ino() != ino {
                // Alguien intercambió la entrada entre nuestras comprobaciones; la devolvemos.
                // No se debe reemplazar una entrada nueva en la ruta original.
                unsafe {
                    libc::renameat2(
                        libc::AT_FDCWD,
                        to.as_ptr(),
                        libc::AT_FDCWD,
                        from.as_ptr(),
                        libc::RENAME_NOREPLACE,
                    );
                }
                return Err(io::Error::other("file changed during secure deletion"));
            }
            return Ok(target);
        }
        let error = io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EEXIST) => continue,
            _ => return Err(error),
        }
    }
    Err(io::Error::new(
        ErrorKind::AlreadyExists,
        "No unique temporary name",
    ))
}

/// Sincroniza el directorio padre para persistir los cambios de nombre o desvinculación.
fn sync_parent(path: &Path) {
    if let Some(parent) = path.parent() {
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }
}

/// Qué puede garantizar una sobrescritura para archivos bajo una ruta dada.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StorageFacts {
    /// El disco subyacente se informa como no rotacional (SSD/NVMe).
    pub solid_state: bool,
    /// Sistema de archivos copy-on-write (btrfs, zfs, bcachefs): las sobrescrituras van a
    /// bloques nuevos.
    pub copy_on_write: bool,
    /// El sistema de archivos reside en un dispositivo dm-crypt (LUKS).
    pub encrypted: bool,
}

/// Recoge características del almacenamiento para explicar las limitaciones del borrado seguro.
pub fn storage_facts(path: &Path) -> StorageFacts {
    let mut facts = StorageFacts::default();

    if let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) {
        // SAFETY: statfs escribe en la estructura puesta a cero que poseemos.
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c_path.as_ptr(), &mut stat) } == 0 {
            const BTRFS: i64 = 0x9123_683E;
            const ZFS: i64 = 0x2FC1_2FC1;
            const BCACHEFS: i64 = 0xCA45_1A4E;
            let kind = stat.f_type as i64;
            facts.copy_on_write = kind == BTRFS || kind == ZFS || kind == BCACHEFS;
        }
    }

    let Ok(meta) = fs::metadata(path) else {
        return facts;
    };
    let dev = meta.dev();
    let (major, minor) = (libc::major(dev), libc::minor(dev));
    let block = PathBuf::from(format!("/sys/dev/block/{}:{}", major, minor));
    let Ok(block) = fs::canonicalize(&block) else {
        return facts;
    };

    // Recorre este dispositivo y todo lo que hay debajo de él (dm-crypt, LVM, particiones).
    let mut stack = vec![block];
    let mut seen = 0;
    while let Some(device) = stack.pop() {
        seen += 1;
        if seen > 32 {
            break;
        }
        if read_trimmed(&device.join("dm/uuid")).is_some_and(|u| u.starts_with("CRYPT-")) {
            facts.encrypted = true;
        }
        // Una partición no tiene cola propia; la tiene su disco padre.
        let rotational = read_trimmed(&device.join("queue/rotational"))
            .or_else(|| read_trimmed(&device.parent()?.join("queue/rotational")));
        if rotational.as_deref() == Some("0") {
            facts.solid_state = true;
        }
        if let Ok(slaves) = fs::read_dir(device.join("slaves")) {
            for slave in slaves.flatten() {
                if let Ok(target) = fs::canonicalize(slave.path()) {
                    stack.push(target);
                }
            }
        }
    }

    facts
}

/// Lee y recorta un atributo del sistema para interpretar las características del dispositivo.
fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use tempfile::TempDir;

    /// Verifica que el borrado seguro sobrescribe el contenido antes de desvincular el archivo.
    #[test]
    fn overwrites_contents_before_unlinking() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("cookies.sqlite");
        let secret = b"SECRET-SESSION-TOKEN".repeat(10_000);
        fs::write(&path, &secret).unwrap();

        // Se mantiene abierto un segundo descriptor: tras la desvinculación sigue viendo el
        // inodo, así que podemos comprobar qué quedó en él.
        let mut witness = File::open(&path).unwrap();
        let meta = fs::symlink_metadata(&path).unwrap();
        let outcome = secure_delete_file(&path, &meta, &AtomicBool::new(false)).unwrap();

        assert_eq!(outcome, SecureOutcome::Overwritten);
        assert!(!path.exists());
        let mut left = Vec::new();
        witness.read_to_end(&mut left).unwrap();
        assert!(left.is_empty(), "file must be truncated");
        // No queda ningún archivo renombrado suelto.
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    /// Verifica que la sobrescritura reemplaza todos los bytes del archivo.
    #[test]
    fn overwrite_replaces_every_byte() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("history");
        let secret = vec![0xAAu8; CHUNK + 4096];
        fs::write(&path, &secret).unwrap();
        let mut file = OpenOptions::new().write(true).open(&path).unwrap();
        overwrite_with_random(&mut file, secret.len() as u64).unwrap();
        drop(file);
        let data = fs::read(&path).unwrap();
        assert_eq!(data.len(), secret.len());
        let same = data.iter().filter(|b| **b == 0xAA).count();
        // Los datos aleatorios coinciden con 0xAA en torno a 1/256 de los bytes.
        assert!(same < data.len() / 100, "{} bytes unchanged", same);
    }

    /// Verifica que el borrado no destruye el contenido conservado por otro enlace duro.
    #[test]
    fn hard_linked_file_keeps_its_other_name_intact() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("a");
        let other = dir.path().join("b");
        fs::write(&path, b"shared data").unwrap();
        fs::hard_link(&path, &other).unwrap();

        let meta = fs::symlink_metadata(&path).unwrap();
        let outcome = secure_delete_file(&path, &meta, &AtomicBool::new(false)).unwrap();

        assert_eq!(outcome, SecureOutcome::UnlinkedOnlyHardLinked);
        assert!(!path.exists());
        assert_eq!(fs::read(&other).unwrap(), b"shared data");
    }

    /// Verifica que se rechaza un archivo sustituido después de su comprobación.
    #[test]
    fn refuses_a_file_swapped_after_the_check() {
        let dir = TempDir::new().unwrap();
        let checked = dir.path().join("checked");
        fs::write(&checked, b"checked").unwrap();
        let meta = fs::symlink_metadata(&checked).unwrap();

        // Ahora hay un archivo distinto en la ruta que se comprobó.
        let path = dir.path().join("swapped");
        fs::write(&path, b"replacement").unwrap();

        assert!(secure_delete_file(&path, &meta, &AtomicBool::new(false)).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"replacement");
        assert_eq!(fs::read(&checked).unwrap(), b"checked");
    }

    /// Verifica que el borrado seguro rechaza enlaces simbólicos.
    #[test]
    fn refuses_symlinks() {
        let dir = TempDir::new().unwrap();
        let target = dir.path().join("target");
        fs::write(&target, b"do not touch").unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let meta = fs::metadata(&target).unwrap();

        assert!(secure_delete_file(&link, &meta, &AtomicBool::new(false)).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"do not touch");
    }

    /// Verifica que la cancelación no deja el archivo a medio retirar tras comenzar su borrado
    /// seguro.
    #[test]
    fn cancellation_before_start_preserves_the_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("big");
        fs::write(&path, vec![1u8; 3 * CHUNK]).unwrap();
        let meta = fs::symlink_metadata(&path).unwrap();
        assert!(secure_delete_file(&path, &meta, &AtomicBool::new(true)).is_err());
        assert_eq!(fs::read(&path).unwrap(), vec![1u8; 3 * CHUNK]);
    }

    /// Verifica que la consulta de características del almacenamiento tolera entornos sin
    /// información.
    #[test]
    fn storage_facts_does_not_panic() {
        let _ = storage_facts(Path::new("/"));
        let _ = storage_facts(Path::new("/nonexistent/path"));
    }

    #[test]
    fn rename_failure_leaves_content_intact() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("data");
        fs::write(&path, b"untouched").unwrap();
        let meta = fs::metadata(&path).unwrap();
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::getuid() } == 0 {
            return;
        }
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o500)).unwrap();
        let r = secure_delete_file(&path, &meta, &AtomicBool::new(false));
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(r.is_err());
        assert_eq!(fs::read(path).unwrap(), b"untouched");
    }
}
