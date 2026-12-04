//! Disco elegido para los análisis. Con un disco elegido, cada análisis sigue funcionando
//! igual, pero solo cuenta lo que vive en ese disco. Sin elegir, se analizan todos.
//!
//! Un disco es un sistema de archivos montado desde un dispositivo, por ejemplo
//! `/dev/nvme1n1p4` montado en `/home`. Una ruta pertenece al disco del montaje más profundo
//! que la contiene.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::RwLock;

/// Un disco que se puede elegir para analizar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Disk {
    /// Dispositivo, por ejemplo `/dev/nvme1n1p4`. Identifica el disco en la configuración.
    pub source: String,
    /// Punto de montaje principal (el más corto), por ejemplo `/home`.
    pub mount: PathBuf,
    pub total: u64,
    pub free: u64,
}

/// Tabla de montajes y disco elegido.
#[derive(Debug, Clone, Default)]
struct Scope {
    source: String,
    /// Todos los montajes, del más profundo al menos profundo.
    mounts: Vec<(PathBuf, String)>,
}

static ACTIVE: AtomicBool = AtomicBool::new(false);
static SCOPE: RwLock<Option<Scope>> = RwLock::new(None);

/// Elige el disco a analizar, o todos con `None`. Un disco que ya no está conectado cuenta
/// como todos.
pub fn select(source: Option<&str>) {
    let scope = source.and_then(|source| {
        let mounts = mount_table();
        mounts
            .iter()
            .any(|(_, s)| s == source)
            .then(|| Scope::new(source, mounts))
    });
    let active = scope.is_some();
    if let Ok(mut guard) = SCOPE.write() {
        *guard = scope;
    }
    ACTIVE.store(active, Ordering::Release);
}

/// Dispositivo del disco elegido, si hay uno.
pub fn selected() -> Option<String> {
    with_scope(|scope| scope.source.clone())
}

/// Punto de montaje principal del disco elegido, si hay uno.
pub fn selected_mount() -> Option<PathBuf> {
    with_scope(Scope::main_mount)
}

/// Indica si la ruta vive en el disco elegido. Sin disco elegido, todo cuenta.
pub fn includes(path: &Path) -> bool {
    with_scope(|scope| scope.includes(path)).unwrap_or(true)
}

/// Indica si vale la pena recorrer una carpeta: está en el disco elegido o contiene alguno de
/// sus montajes. Sirve para no recorrer discos que no se van a contar.
pub fn may_contain(dir: &Path) -> bool {
    with_scope(|scope| scope.may_contain(dir)).unwrap_or(true)
}

fn with_scope<T>(f: impl FnOnce(&Scope) -> T) -> Option<T> {
    if !ACTIVE.load(Ordering::Acquire) {
        return None;
    }
    SCOPE.read().ok()?.as_ref().map(f)
}

impl Scope {
    fn new(source: &str, mut mounts: Vec<(PathBuf, String)>) -> Self {
        mounts.sort_by_key(|(mount, _)| std::cmp::Reverse(mount.components().count()));
        Self {
            source: source.to_string(),
            mounts,
        }
    }

    fn owner(&self, path: &Path) -> Option<&str> {
        self.mounts
            .iter()
            .find(|(mount, _)| path.starts_with(mount))
            .map(|(_, source)| source.as_str())
    }

    fn includes(&self, path: &Path) -> bool {
        // Las rutas relativas no se pueden ubicar; se dejan pasar como antes.
        !path.is_absolute() || self.owner(path) == Some(self.source.as_str())
    }

    fn may_contain(&self, dir: &Path) -> bool {
        self.includes(dir)
            || self
                .mounts
                .iter()
                .any(|(mount, source)| *source == self.source && mount.starts_with(dir))
    }

    fn main_mount(&self) -> PathBuf {
        self.mounts
            .iter()
            .filter(|(_, source)| *source == self.source)
            .map(|(mount, _)| mount.clone())
            .min_by_key(|mount| mount.components().count())
            .unwrap_or_else(|| PathBuf::from("/"))
    }
}

/// Lee todos los montajes como (punto de montaje, dispositivo).
fn mount_table() -> Vec<(PathBuf, String)> {
    std::fs::read_to_string("/proc/self/mountinfo")
        .map(|text| parse_mountinfo(&text))
        .unwrap_or_default()
}

/// Interpreta /proc/self/mountinfo. El punto de montaje es el quinto campo y el dispositivo
/// va dos campos después del separador `-`.
fn parse_mountinfo(text: &str) -> Vec<(PathBuf, String)> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split(' ').collect();
            let mount = fields.get(4)?;
            let dash = fields.iter().position(|f| *f == "-")?;
            let source = fields.get(dash + 2)?;
            Some((PathBuf::from(unescape(mount)), unescape(source)))
        })
        .collect()
}

/// mountinfo escribe espacios y otros caracteres como `\040`.
fn unescape(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 4 <= bytes.len() {
            let digits = std::str::from_utf8(&bytes[i + 1..i + 4]).unwrap_or("");
            if let Ok(value) = u8::from_str_radix(digits, 8) {
                out.push(value);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Discos que se pueden analizar: dispositivos reales montados, sin la partición de
/// arranque.
pub fn disks() -> Vec<Disk> {
    disks_from(mount_table())
        .into_iter()
        .filter_map(|(source, mount)| {
            let (total, free) = space(&mount)?;
            (total > 0).then_some(Disk {
                source,
                mount,
                total,
                free,
            })
        })
        .collect()
}

/// Agrupa los montajes por dispositivo y se queda con el punto de montaje más corto de cada
/// uno, ordenados por ruta.
fn disks_from(mounts: Vec<(PathBuf, String)>) -> Vec<(String, PathBuf)> {
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for (mount, source) in mounts {
        let real = source.starts_with("/dev/") && !source.starts_with("/dev/loop");
        let boot = mount.starts_with("/boot") || mount.starts_with("/efi");
        if !real || boot {
            continue;
        }
        match found.iter_mut().find(|(s, _)| *s == source) {
            Some((_, shortest)) => {
                if mount.components().count() < shortest.components().count() {
                    *shortest = mount;
                }
            }
            None => found.push((source, mount)),
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    found
}

/// Bytes totales y libres del sistema de archivos que contiene la ruta.
pub fn space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs solo escribe en la estructura que se le pasa.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    let block = stat.f_frsize as u64;
    let total = stat.f_blocks as u64 * block;
    Some((total, (stat.f_bavail as u64 * block).min(total)))
}

/// Carpetas donde buscar archivos del usuario. Sin disco elegido, o si el elegido tiene la
/// carpeta personal, es la carpeta personal. Si es otro disco de datos (como `/home2`), su
/// punto de montaje. El disco del sistema sin la carpeta personal no tiene archivos del
/// usuario que revisar.
pub fn user_roots(home: &Path) -> Vec<PathBuf> {
    match selected_mount() {
        None => vec![home.to_path_buf()],
        Some(_) if includes(home) => vec![home.to_path_buf()],
        Some(mount) if mount != Path::new("/") => vec![mount],
        Some(_) => Vec::new(),
    }
}

/// Carpeta cuyo disco se muestra en los indicadores de espacio: la del disco elegido o, si
/// se analizan todos, la carpeta personal.
pub fn usage_root() -> PathBuf {
    selected_mount()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Vec<(PathBuf, String)> {
        vec![
            ("/".into(), "/dev/sys".into()),
            ("/home".into(), "/dev/home".into()),
            ("/home2".into(), "/dev/extra".into()),
            ("/tmp".into(), "tmpfs".into()),
            ("/boot".into(), "/dev/boot".into()),
            ("/var/snap".into(), "/dev/loop3".into()),
            ("/srv/data".into(), "/dev/home".into()),
        ]
    }

    #[test]
    fn a_path_belongs_to_its_deepest_mount() {
        let scope = Scope::new("/dev/home", table());
        assert!(scope.includes(Path::new("/home/u/.cache/x")));
        assert!(scope.includes(Path::new("/srv/data/file")));
        assert!(!scope.includes(Path::new("/home2/u/file")));
        assert!(!scope.includes(Path::new("/var/cache/pacman")));
        assert!(!scope.includes(Path::new("/tmp/x")));
        assert!(scope.includes(Path::new("relative")));
        assert_eq!(scope.main_mount(), PathBuf::from("/home"));
    }

    #[test]
    fn walkers_only_enter_folders_that_can_reach_the_disk() {
        let scope = Scope::new("/dev/home", table());
        assert!(scope.may_contain(Path::new("/")));
        assert!(scope.may_contain(Path::new("/srv")));
        assert!(scope.may_contain(Path::new("/home/u")));
        assert!(!scope.may_contain(Path::new("/usr")));
        assert!(!scope.may_contain(Path::new("/home2")));
    }

    #[test]
    fn disks_skip_boot_loops_and_virtual_filesystems() {
        assert_eq!(
            disks_from(table()),
            vec![
                ("/dev/sys".to_string(), PathBuf::from("/")),
                ("/dev/home".to_string(), PathBuf::from("/home")),
                ("/dev/extra".to_string(), PathBuf::from("/home2")),
            ]
        );
    }

    #[test]
    fn mountinfo_fields_and_escapes_are_read() {
        let text = "36 1 259:4 / /home rw,relatime shared:2 - ext4 /dev/nvme1n1p4 rw\n\
                    40 1 0:30 / /mnt/my\\040disk rw - ext4 /dev/sdb1 rw\n\
                    41 1 0:31 / /proc rw - proc proc rw";
        assert_eq!(
            parse_mountinfo(text),
            vec![
                (PathBuf::from("/home"), "/dev/nvme1n1p4".to_string()),
                (PathBuf::from("/mnt/my disk"), "/dev/sdb1".to_string()),
                (PathBuf::from("/proc"), "proc".to_string()),
            ]
        );
    }
}
