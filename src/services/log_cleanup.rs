use std::path::PathBuf;
use std::process::Command;

/// Elige el primer ejecutable que sea un archivo existente para localizar herramientas del
/// sistema.
fn first_existing(candidates: &[&str]) -> Option<PathBuf> {
    candidates
        .iter()
        .map(PathBuf::from)
        .find(|path| path.is_file())
}

/// Localiza las herramientas del diario y de autorización para saber si puede ofrecerse su
/// limpieza.
fn journal_tools() -> Option<(PathBuf, PathBuf)> {
    let pkexec = first_existing(&["/usr/bin/pkexec", "/bin/pkexec"])?;
    let journalctl = first_existing(&["/usr/bin/journalctl", "/bin/journalctl"])?;
    Some((pkexec, journalctl))
}

/// Comprueba la disponibilidad de herramientas antes de ofrecer la limpieza del diario del
/// sistema.
pub fn system_journal_available() -> bool {
    journal_tools().is_some()
}

/// Mide el diario legible, incluidos los archivos activos; informa del uso revisable, no
/// garantiza cuánto liberará el vaciado.
pub(crate) fn system_journal_size(cancel: &std::sync::atomic::AtomicBool) -> u64 {
    use std::sync::atomic::Ordering;
    let mut size = 0;
    for entry in walkdir::WalkDir::new("/var/log/journal")
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if entry.file_type().is_file() {
            if let Ok(meta) = entry.metadata() {
                size += meta.len();
            }
        }
    }
    size
}

/// Solicita autorización mediante PolicyKit y delega en journalctl la retirada de archivos
/// archivados según su antigüedad; conserva el diario activo.
pub fn vacuum_system_journal(retention_days: u32) -> Result<String, String> {
    if crate::services::simulation::active() {
        return super::simulation::command();
    }
    let (pkexec, journalctl) = journal_tools().ok_or_else(|| {
        "System journal cleanup requires pkexec and journalctl on the host".to_string()
    })?;
    let retention = format!("--vacuum-time={}d", retention_days.clamp(1, 3650));

    let output = Command::new(pkexec)
        .arg(journalctl)
        .arg(retention)
        .output()
        .map_err(|error| format!("Could not start journal cleanup: {error}"))?;

    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if output.status.success() {
        Ok(if !stdout.is_empty() {
            stdout
        } else if !stderr.is_empty() {
            stderr
        } else {
            "System journal cleanup completed".to_string()
        })
    } else if stderr.is_empty() {
        Err(format!(
            "System journal cleanup failed with status {}",
            output.status
        ))
    } else {
        Err(stderr)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifica que la búsqueda de herramientas omite las rutas inexistentes.
    #[test]
    fn first_existing_ignores_missing_candidates() {
        assert_eq!(
            first_existing(&["/definitely/missing/magnifico-command"]),
            None
        );
    }

    /// Verifica que las herramientas detectadas deben ser archivos regulares.
    #[test]
    fn paths_must_point_to_regular_files() {
        assert_eq!(
            first_existing(&[std::path::Path::new("/").to_str().unwrap()]),
            None
        );
    }
}
