//! Tipografía integrada (National Park, SIL Open Font License, ver data/fonts/OFL.txt).

use std::ffi::{c_char, c_int, c_void, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub const FAMILY: &str = "National Park";
const NATIONAL_PARK: &[u8] = include_bytes!("../data/fonts/NationalPark.ttf");

#[link(name = "fontconfig")]
extern "C" {
    /// Declara la llamada de Fontconfig para registrar la fuente integrada en el proceso sin
    /// modificar las fuentes del sistema.
    fn FcConfigAppFontAddFile(config: *mut c_void, file: *const c_char) -> c_int;
}

/// Mantiene una copia de la fuente integrada en disco porque Fontconfig necesita una ruta; solo
/// la reescribe si cambia.
fn stable_copy(dir: &Path) -> Option<PathBuf> {
    let path = dir.join("NationalPark.ttf");
    if std::fs::read(&path).ok().as_deref() != Some(NATIONAL_PARK) {
        std::fs::create_dir_all(dir).ok()?;
        let temp = dir.join(".NationalPark.ttf.tmp");
        std::fs::write(&temp, NATIONAL_PARK).ok()?;
        std::fs::rename(&temp, &path).ok()?;
    }
    Some(path)
}

/// Registra National Park antes de crear el mapa de fuentes de GTK; permite usar la fuente del
/// tema si falla.
pub fn register() -> bool {
    let dir = glib::user_data_dir().join("magnifico").join("fonts");
    let Some(path) = stable_copy(&dir) else {
        tracing::warn!("Could not store the bundled font");
        return false;
    };
    let Ok(file) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: una configuración nula significa la actual de fontconfig; `file` es
    // una ruta válida terminada en NUL que sobrevive a la llamada.
    let added = unsafe { FcConfigAppFontAddFile(std::ptr::null_mut(), file.as_ptr()) } != 0;
    if !added {
        tracing::warn!("Could not register the bundled font");
    }
    added
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifica que la copia de la fuente coincide con el recurso y no se reescribe
    /// innecesariamente.
    #[test]
    fn stable_copy_writes_once_and_matches_the_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let path = stable_copy(dir.path()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), NATIONAL_PARK);
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(stable_copy(dir.path()).unwrap(), path);
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            modified
        );
    }
}
