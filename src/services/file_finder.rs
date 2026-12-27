//! Busca archivos grandes y archivos duplicados en una carpeta. Ambas búsquedas solo leen;
//! retirar lo que encuentran pasa por `remove_with_progress` con la forma de borrar elegida.
//!
//! La búsqueda de duplicados sigue el enfoque de Purge (MIT): agrupar por tamaño, luego
//! por un hash del inicio y el final de cada archivo, y solo entonces calcular el hash
//! de archivos completos, de modo que la mayoría de los archivos nunca se leen por entero.

use super::storage_analyzer::{StorageNodeKind, TrashTarget};
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::SystemTime;
use walkdir::WalkDir;

/// Como máximo se listan esta cantidad de archivos grandes, del mayor al menor.
const MAX_LARGE_FILES: usize = 1000;
/// Bytes leídos de cada extremo de un archivo para la comprobación rápida de duplicados.
const EDGE_BYTES: u64 = 16 * 1024;

/// Tipo aproximado de un archivo, deducido de su nombre, para los chips de filtro.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    Video,
    Image,
    Audio,
    DiskImage,
    VirtualMachine,
    AiModel,
    Archive,
    Incomplete,
    Other,
}

impl FileKind {
    #[allow(dead_code)] // Se conserva para consumidores de tipos de archivo fuera de la página de revisión.
    pub const FILTERS: [FileKind; 8] = [
        Self::Video,
        Self::Image,
        Self::Audio,
        Self::DiskImage,
        Self::VirtualMachine,
        Self::AiModel,
        Self::Archive,
        Self::Incomplete,
    ];

    /// Proporciona el título visible para identificar este elemento en la interfaz.
    #[allow(dead_code)]
    pub fn title(self) -> &'static str {
        match self {
            Self::Video => "Videos",
            Self::Image => "Images",
            Self::Audio => "Audio",
            Self::DiskImage => "Disk Images",
            Self::VirtualMachine => "Virtual Machines",
            Self::AiModel => "AI Models",
            Self::Archive => "Archives",
            Self::Incomplete => "Unfinished Downloads",
            Self::Other => "Other",
        }
    }

    /// Selecciona el nombre del icono que representa este elemento en la interfaz.
    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Video => "pc-video-x-generic-symbolic",
            Self::Image => "pc-image-x-generic-symbolic",
            Self::Audio => "pc-audio-x-generic-symbolic",
            Self::DiskImage => "pc-media-optical-symbolic",
            Self::VirtualMachine => "pc-computer-symbolic",
            Self::AiModel => "pc-applications-science-symbolic",
            Self::Archive => "pc-package-x-generic-symbolic",
            Self::Incomplete => "pc-folder-download-symbolic",
            Self::Other => "pc-text-x-generic-symbolic",
        }
    }

    /// Clasifica el archivo por su nombre para asignarle un tipo legible en la lista.
    pub fn of(path: &Path) -> FileKind {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let ext = name.rsplit('.').next().unwrap_or("");
        match ext {
            "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "wmv" | "flv" | "mpg" | "mpeg"
            | "ts" | "m2ts" => Self::Video,
            "jpg" | "jpeg" | "png" | "gif" | "webp" | "tif" | "tiff" | "bmp" | "heic" | "avif"
            | "raw" | "cr2" | "nef" | "arw" | "dng" | "psd" | "xcf" | "kra" => Self::Image,
            "mp3" | "flac" | "wav" | "ogg" | "opus" | "m4a" | "aac" | "wma" => Self::Audio,
            "iso" | "img" | "dmg" => Self::DiskImage,
            "qcow2" | "qcow" | "vdi" | "vmdk" | "vhd" | "vhdx" | "ova" | "ovf" => {
                Self::VirtualMachine
            }
            "gguf" | "ggml" | "safetensors" | "ckpt" | "pt" | "pth" | "onnx" => Self::AiModel,
            "bin"
                if ["model", "pytorch", "weights"]
                    .iter()
                    .any(|w| name.contains(w)) =>
            {
                Self::AiModel
            }
            "data" if name.contains(".onnx.") => Self::AiModel,
            "zip" | "tar" | "gz" | "tgz" | "xz" | "txz" | "bz2" | "zst" | "7z" | "rar" | "deb"
            | "rpm" | "appimage" | "flatpak" => Self::Archive,
            "part" | "crdownload" | "partial" | "download" | "!qb" => Self::Incomplete,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone)]
pub struct FoundFile {
    pub root: PathBuf,
    stamp: super::storage_analyzer::Stamp,
    pub path: PathBuf,
    pub size: u64,
    pub modified: Option<SystemTime>,
    /// Última apertura, hasta donde la registra el sistema de archivos (relatime).
    pub accessed: Option<SystemTime>,
    pub kind: FileKind,
    device: u64,
    inode: u64,
}

impl FoundFile {
    /// Construye la entrada a partir de los metadatos para conservar su identidad y tamaño
    /// revisados.
    fn from_meta(root: &Path, path: PathBuf, meta: &fs::Metadata) -> Self {
        Self {
            root: root.to_owned(),
            stamp: super::storage_analyzer::Stamp::new(meta),
            kind: FileKind::of(&path),
            size: meta.len(),
            modified: meta.modified().ok(),
            accessed: meta.accessed().ok(),
            device: meta.dev(),
            inode: meta.ino(),
            path,
        }
    }

    /// Verifica la copia que se va a conservar con los metadatos del análisis.
    pub(crate) fn unchanged(&self) -> bool {
        fs::symlink_metadata(&self.path)
            .is_ok_and(|meta| self.stamp == super::storage_analyzer::Stamp::new(&meta))
    }

    /// Convierte el archivo revisado en un objetivo de papelera para revalidarlo antes de
    /// moverlo.
    pub fn trash_target(&self) -> TrashTarget {
        TrashTarget {
            inventory: std::sync::Arc::new([(self.path.clone(), self.stamp.clone())].into()),
            path: self.path.clone(),
            kind: StorageNodeKind::File,
            size: self.size,
            device: self.device,
            inode: self.inode,
        }
    }
}

/// Recorre archivos regulares del mismo disco sin seguir enlaces y omite la papelera y las
/// carpetas rechazadas para acotar el inventario.
fn regular_files<'a>(
    root: &'a Path,
    skip_dir: impl Fn(&Path) -> bool + 'a,
    cancelled: &'a AtomicBool,
) -> impl Iterator<Item = (PathBuf, fs::Metadata)> + 'a {
    let trash = dirs::data_local_dir().map(|d| d.join("Trash"));
    WalkDir::new(root)
        .follow_links(false)
        .same_file_system(true)
        .into_iter()
        .filter_entry(move |entry| {
            if cancelled.load(Ordering::Relaxed) {
                return false;
            }
            if entry.depth() == 0 || !entry.file_type().is_dir() {
                return true;
            }
            Some(entry.path()) != trash.as_deref() && !skip_dir(entry.path())
        })
        .flatten()
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            Some((entry.into_path(), meta))
        })
}

/// Reúne y ordena los archivos grandes para facilitar la revisión del mayor espacio ocupado.
#[cfg(test)]
pub fn find_large_files(
    root: &Path,
    min_size: u64,
    seen: &AtomicUsize,
    cancelled: &AtomicBool,
) -> Vec<FoundFile> {
    rank_large(
        root,
        min_size,
        seen,
        regular_files(root, |_| false, cancelled),
    )
}

fn rank_large(
    root: &Path,
    min_size: u64,
    seen: &AtomicUsize,
    files: impl Iterator<Item = (PathBuf, fs::Metadata)>,
) -> Vec<FoundFile> {
    let mut found = Vec::new();
    // El archivo retenido más pequeño se expulsa primero. En caso de empate, se expulsa el
    // más reciente.
    let mut ranking = BinaryHeap::new();
    for (order, (path, meta)) in files.enumerate() {
        seen.fetch_add(1, Ordering::Relaxed);
        let size = meta.len();
        if size < min_size {
            continue;
        }
        let slot = if found.len() < MAX_LARGE_FILES {
            found.push(FoundFile::from_meta(root, path, &meta));
            found.len() - 1
        } else {
            let mut smallest = ranking.peek_mut().expect("full result set has a ranking");
            let (Reverse(cutoff), _, slot) = *smallest;
            if size <= cutoff {
                continue;
            }
            found[slot] = FoundFile::from_meta(root, path, &meta);
            *smallest = (Reverse(size), order, slot);
            continue;
        };
        ranking.push((Reverse(size), order, slot));
    }

    let ranked = ranking.into_sorted_vec().into_iter();
    // Reutiliza los huecos ordenados para llevar cada resultado a su orden de presentación.
    let mut slots: Vec<_> = found.into_iter().map(Some).collect();
    ranked
        .map(|(_, _, slot)| slots[slot].take().unwrap())
        .collect()
}

#[derive(Debug, Clone)]
pub struct DuplicateGroup {
    /// Mismo contenido en todos los archivos. `files[0]` es el que se sugiere conservar.
    pub files: Vec<FoundFile>,
}

impl DuplicateGroup {
    /// Calcula o presenta el tamaño de los datos para informar del espacio que ocupan.
    pub fn size(&self) -> u64 {
        self.files.first().map(|f| f.size).unwrap_or(0)
    }

    /// Calcula el espacio de las copias redundantes para estimar cuánto recuperaría eliminar
    /// duplicados.
    pub fn wasted(&self) -> u64 {
        self.size() * (self.files.len().saturating_sub(1) as u64)
    }
}

/// Progreso de una búsqueda de duplicados, legible desde el hilo de la interfaz.
#[derive(Default)]
pub struct DuplicateProgress {
    pub files_seen: AtomicUsize,
    pub files_to_hash: AtomicUsize,
    pub files_hashed: AtomicUsize,
}

/// Confirma contenido idéntico mediante hashes y ordena por espacio desperdiciado; omite
/// carpetas ocultas y compilaciones regenerables para no proponer copias esperables.
#[cfg(test)]
pub fn find_duplicates(
    root: &Path,
    min_size: u64,
    progress: &DuplicateProgress,
    cancelled: &AtomicBool,
) -> Vec<DuplicateGroup> {
    scan_large(root, min_size, progress, cancelled).1
}

/// Comparte la lectura de metadatos. Solo la detección de duplicados excluye
/// directorios ocultos y de compilación y colapsa enlaces duros.
pub fn scan_large(
    root: &Path,
    min_size: u64,
    progress: &DuplicateProgress,
    cancelled: &AtomicBool,
) -> (Vec<FoundFile>, Vec<DuplicateGroup>) {
    let mut by_size: HashMap<u64, Vec<FoundFile>> = HashMap::new();
    let mut inodes = HashSet::new();
    let files = regular_files(root, |_| false, cancelled).inspect(|(path, meta)| {
        if meta.len() < min_size.max(1) {
            return;
        }
        let hidden = path
            .strip_prefix(root)
            .ok()
            .and_then(Path::parent)
            .is_some_and(|dir| {
                dir.iter().any(|part| {
                    let name = part.to_string_lossy();
                    name.starts_with('.')
                        || matches!(
                            name.as_ref(),
                            "node_modules" | "target" | "venv" | "__pycache__" | "build"
                        )
                })
            });
        if !hidden && inodes.insert((meta.dev(), meta.ino())) {
            by_size
                .entry(meta.len())
                .or_default()
                .push(FoundFile::from_meta(root, path.clone(), meta));
        }
    });
    let large = rank_large(root, min_size, &progress.files_seen, files);
    let candidates: Vec<Vec<FoundFile>> = by_size
        .into_values()
        .filter(|files| files.len() > 1)
        .collect();
    progress
        .files_to_hash
        .store(candidates.iter().map(Vec::len).sum(), Ordering::Relaxed);

    // 2. Mismos inicio y fin, 3. mismo hash completo.
    let mut groups: Vec<DuplicateGroup> = candidates
        .into_par_iter()
        .flat_map_iter(|files| {
            let quick = split_by(files, |file| edge_hash(&file.path, file.size));
            quick
                .into_iter()
                .flat_map(|files| split_by(files, |file| full_hash(&file.path, cancelled)))
                .inspect(|files| {
                    progress
                        .files_hashed
                        .fetch_add(files.len(), Ordering::Relaxed);
                })
                .collect::<Vec<_>>()
        })
        .map(|mut files| {
            files.sort_by(keep_first);
            DuplicateGroup { files }
        })
        .collect();
    if cancelled.load(Ordering::Relaxed) {
        return (large, Vec::new());
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.wasted()));
    (large, groups)
}

/// Divide los candidatos según una clave para reducir las comparaciones de duplicados.
fn split_by<K: Eq + std::hash::Hash>(
    files: Vec<FoundFile>,
    key: impl Fn(&FoundFile) -> Option<K>,
) -> Vec<Vec<FoundFile>> {
    let mut groups: HashMap<K, Vec<FoundFile>> = HashMap::new();
    for file in files {
        if let Some(k) = key(&file) {
            groups.entry(k).or_default().push(file);
        }
    }
    groups.into_values().filter(|g| g.len() > 1).collect()
}

/// Calcula un hash de los extremos para descartar archivos distintos antes de leerlos
/// completos.
fn edge_hash(path: &Path, size: u64) -> Option<[u8; 32]> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0; EDGE_BYTES.min(size) as usize];
    file.read_exact(&mut buffer).ok()?;
    hasher.update(&buffer);
    if size > EDGE_BYTES {
        file.seek(SeekFrom::Start(size - buffer.len() as u64))
            .ok()?;
        file.read_exact(&mut buffer).ok()?;
        hasher.update(&buffer);
    }
    Some(*hasher.finalize().as_bytes())
}

/// Calcula el hash de todo el archivo para confirmar la igualdad de contenido entre candidatos.
fn full_hash(path: &Path, cancelled: &AtomicBool) -> Option<[u8; 32]> {
    let mut file = fs::File::open(path).ok()?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0; 1024 * 1024];
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return None;
        }
        let read = file.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Some(*hasher.finalize().as_bytes())
}

/// Prioriza la copia fuera de descargas o temporales, después la más antigua y la ruta más
/// corta para sugerir cuál conservar.
fn keep_first(a: &FoundFile, b: &FoundFile) -> std::cmp::Ordering {
    let transient = |file: &FoundFile| {
        file.path.components().any(|c| {
            let name = c.as_os_str().to_string_lossy().to_lowercase();
            matches!(
                name.as_str(),
                "downloads" | "descargas" | "tmp" | "temp" | "copy" | "backup"
            )
        })
    };
    transient(a)
        .cmp(&transient(b))
        .then_with(|| a.modified.cmp(&b.modified))
        .then_with(|| a.path.as_os_str().len().cmp(&b.path.as_os_str().len()))
        .then_with(|| a.path.cmp(&b.path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Verifica que el tipo de archivo se deduce de su nombre.
    #[test]
    fn kinds_come_from_the_file_name() {
        assert_eq!(FileKind::of(Path::new("/a/movie.MKV")), FileKind::Video);
        assert_eq!(FileKind::of(Path::new("/a/arch.iso")), FileKind::DiskImage);
        assert_eq!(FileKind::of(Path::new("/a/llama.gguf")), FileKind::AiModel);
        assert_eq!(FileKind::of(Path::new("/a/firmware.bin")), FileKind::Other);
        assert_eq!(FileKind::of(Path::new("/a/weights.bin")), FileKind::AiModel);
        assert_eq!(
            FileKind::of(Path::new("/a/enc.onnx.data")),
            FileKind::AiModel
        );
        assert_eq!(
            FileKind::of(Path::new("/a/x.zip.part")),
            FileKind::Incomplete
        );
    }

    /// Verifica que los archivos grandes se muestran de mayor a menor tamaño.
    #[test]
    fn large_files_are_listed_largest_first() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("small"), vec![0; 10]).unwrap();
        fs::write(dir.path().join("big"), vec![0; 300]).unwrap();
        fs::write(dir.path().join("bigger"), vec![0; 500]).unwrap();
        let found = find_large_files(
            dir.path(),
            100,
            &AtomicUsize::new(0),
            &AtomicBool::new(false),
        );
        let names: Vec<_> = found
            .iter()
            .map(|f| f.path.file_name().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["bigger", "big"]);
    }

    /// Verifica que limitar el inventario conserva el mismo orden estable que ordenar todos los
    /// archivos.
    #[test]
    fn capped_large_files_match_stable_full_sort() {
        let dir = TempDir::new().unwrap();
        for i in 0..MAX_LARGE_FILES + 80 {
            fs::write(dir.path().join(i.to_string()), vec![0; i % 13]).unwrap();
        }
        let cancelled = AtomicBool::new(false);
        let mut expected: Vec<_> = regular_files(dir.path(), |_| false, &cancelled)
            .map(|(path, meta)| (path, meta.len()))
            .collect();
        expected.sort_by_key(|entry| Reverse(entry.1));
        let seen = AtomicUsize::new(0);
        let found = find_large_files(dir.path(), 0, &seen, &cancelled);
        assert_eq!(seen.load(Ordering::Relaxed), expected.len());
        assert!(found.into_iter().map(|file| file.path).eq(expected
            .into_iter()
            .take(MAX_LARGE_FILES)
            .map(|entry| entry.0)));
    }

    /// Verifica que los duplicados exigen contenido igual y excluyen enlaces duros y archivos
    /// distintos de igual tamaño.
    #[test]
    fn finds_copies_but_not_same_sized_or_hard_linked_files() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        let content = vec![7u8; 40_000];
        let mut other = content.clone();
        other[20_000] = 8; // mismo tamaño, mismos extremos, centro distinto
        fs::create_dir_all(root.join("Downloads")).unwrap();
        fs::write(root.join("photo.jpg"), &content).unwrap();
        fs::write(root.join("Downloads/photo.jpg"), &content).unwrap();
        fs::write(root.join("other.jpg"), &other).unwrap();
        fs::hard_link(root.join("photo.jpg"), root.join("link.jpg")).unwrap();

        let groups = find_duplicates(
            root,
            1,
            &DuplicateProgress::default(),
            &AtomicBool::new(false),
        );
        assert_eq!(groups.len(), 1);
        let files = &groups[0].files;
        assert_eq!(files.len(), 2);
        // Se sugiere conservar la copia fuera de Downloads.
        assert!(!files[0].path.starts_with(root.join("Downloads")));
        assert_eq!(groups[0].wasted(), 40_000);
    }
}
