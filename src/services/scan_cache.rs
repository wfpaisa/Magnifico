//! Totales persistidos pequeños. El trabajador es dueño de todas las escrituras y
//! agrupa las actualizaciones.
use crate::storage::Storage;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read},
    path::Path,
    sync::{mpsc, Mutex},
    time::Duration,
};

const VERSION: u32 = 1;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScanSummary {
    pub version: u32,
    /// caches, dev, system, large, apps, leftovers, models, games
    pub bytes: [u64; 8],
    /// large, apps, leftovers, models, games
    pub counts: [usize; 5],
    pub trash_bytes: u64,
    pub saved_at: i64,
    // Conserva el gráfico del resumen y los importes seguros hasta que lleguen lecturas
    // frescas.
    pub total: u64,
    pub free: u64,
    pub safe: [u64; 3],
    /// Cuándo terminó el último análisis completo. Las cachés antiguas carecen de él y
    /// reanalizan una vez.
    #[serde(default)]
    pub scanned_at: i64,
    /// Espacio en disco usado en aquel análisis, menos lo que la aplicación liberó desde
    /// entonces. Una lectura distinta al arrancar significa que otra cosa cambió el disco.
    #[serde(default)]
    pub scan_used: u64,
}
impl Default for ScanSummary {
    /// Construye los valores iniciales de este tipo para disponer de una configuración de
    /// referencia en el resumen persistido.
    fn default() -> Self {
        Self {
            version: VERSION,
            bytes: [0; 8],
            counts: [0; 5],
            trash_bytes: 0,
            saved_at: 0,
            total: 0,
            free: 0,
            safe: [0; 3],
            scanned_at: 0,
            scan_used: 0,
        }
    }
}

/// Recupera el resumen persistido para mostrar datos iniciales mientras se valida el
/// inventario.
pub fn load() -> Option<ScanSummary> {
    load_from(&Storage::data_dir().join("cache/summary.json"))
}
/// Lee un archivo de caché concreto y tolera datos ausentes o inválidos para no impedir el
/// arranque.
fn load_from(path: &Path) -> Option<ScanSummary> {
    // Un resumen es minúsculo; rechazar archivos inesperadamente grandes antes de analizar.
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(65_537)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > 65_536 {
        return None;
    }
    let summary: ScanSummary = serde_json::from_slice(&bytes).ok()?;
    (summary.version == VERSION).then_some(summary)
}
/// Guarda el resumen del análisis para reutilizarlo en la siguiente sesión.
fn save(path: &Path, summary: &ScanSummary) -> io::Result<()> {
    let bytes = serde_json::to_vec(summary)?;
    fs::create_dir_all(path.parent().unwrap())?;
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = fs::write(&temporary, bytes).and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

enum Message {
    Save(ScanSummary),
    Flush(mpsc::Sender<io::Result<()>>),
}
struct Cache {
    latest: Mutex<Option<ScanSummary>>,
    sender: mpsc::Sender<Message>,
}
static CACHE: Lazy<Cache> = Lazy::new(|| {
    let latest = Mutex::new(load());
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let path = Storage::data_dir().join("cache/summary.json");
        let mut pending = None;
        loop {
            let message = if pending.is_some() {
                receiver.recv_timeout(Duration::from_secs(1))
            } else {
                receiver
                    .recv()
                    .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
            };
            match message {
                Ok(Message::Save(summary)) => pending = Some(summary),
                Ok(Message::Flush(reply)) => {
                    let result = pending.as_ref().map_or(Ok(()), |s| save(&path, s));
                    if result.is_ok() {
                        pending = None;
                    }
                    let _ = reply.send(result);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(summary) = pending.take() {
                        if let Err(error) = save(&path, &summary) {
                            tracing::warn!("Could not save scan summary: {error}");
                            pending = Some(summary);
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    Cache { latest, sender }
});

/// Un análisis completo se reutiliza durante este tiempo cuando el disco no cambió.
pub const MAX_AGE_SECS: i64 = 12 * 3600;
impl ScanSummary {
    /// Reutiliza un resumen reciente si el uso del disco varió menos de un GiB o del 0,5 por
    /// ciento, contando lo limpiado por la aplicación, para evitar mediciones completas
    /// innecesarias.
    pub fn still_valid(&self, now: i64, used_now: u64) -> bool {
        let tolerance = (1u64 << 30).max(self.total / 200);
        self.scanned_at > 0
            && now >= self.scanned_at
            && now - self.scanned_at < MAX_AGE_SECS
            && self.scan_used.abs_diff(used_now) < tolerance
    }
}

/// Carga la caché antes de inicializar GTK para evitar que la lectura inicial bloquee su hilo
/// principal.
pub fn init() {
    Lazy::force(&CACHE);
}
/// Obtiene una copia del resumen actual para consultarlo sin retener el bloqueo.
pub fn snapshot() -> Option<ScanSummary> {
    if crate::services::simulation::active() {
        return None;
    }
    CACHE.latest.lock().unwrap().clone()
}
/// Modifica el resumen compartido para reflejar las mediciones o eliminaciones recientes.
pub fn update(mut summary: ScanSummary) {
    if crate::services::simulation::active() {
        return;
    }
    let mut latest = CACHE.latest.lock().unwrap();
    summary.saved_at = latest.as_ref().map_or(0, |s| s.saved_at);
    if latest.as_ref() == Some(&summary) {
        return;
    }
    summary.saved_at = chrono::Utc::now().timestamp();
    *latest = Some(summary.clone());
    let _ = CACHE.sender.send(Message::Save(summary));
}
/// Espera a que el trabajador guarde el último resumen antes de cerrar para no perder el estado
/// pendiente.
pub fn flush() -> io::Result<()> {
    let (tx, rx) = mpsc::channel();
    CACHE
        .sender
        .send(Message::Flush(tx))
        .map_err(io::Error::other)?;
    rx.recv().map_err(io::Error::other)?
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Verifica que el resumen puede guardarse y recuperarse sin perder sus datos.
    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cache/summary.json");
        let summary = ScanSummary {
            bytes: [1, 2, 3, 4, 5, 6, 7, 8],
            counts: [9, 10, 11, 12, 13],
            trash_bytes: 14,
            saved_at: 15,
            ..Default::default()
        };
        save(&path, &summary).unwrap();
        assert_eq!(load_from(&path), Some(summary));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
    /// Verifica que la caché solo se reutiliza mientras es reciente y el disco no ha cambiado.
    #[test]
    fn cache_is_reused_only_while_recent_and_disk_unchanged() {
        let gib = 1u64 << 30;
        let summary = ScanSummary {
            total: 100 * gib,
            scanned_at: 1_000_000,
            scan_used: 50 * gib,
            ..Default::default()
        };
        assert!(summary.still_valid(1_000_060, 50 * gib + gib / 2));
        assert!(!summary.still_valid(1_000_060, 52 * gib));
        assert!(!summary.still_valid(1_000_000 + MAX_AGE_SECS, 50 * gib));
        assert!(!summary.still_valid(999_000, 50 * gib));
        let never = ScanSummary::default();
        assert!(!never.still_valid(1, 0));
    }
    /// Verifica que siguen cargándose resúmenes antiguos sin fecha de análisis.
    #[test]
    fn summaries_without_scan_time_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("summary.json");
        fs::write(
            &path,
            br#"{"version":1,"bytes":[0,0,0,0,0,0,0,0],"counts":[0,0,0,0,0],"trash_bytes":0,"saved_at":0,"total":0,"free":0,"safe":[0,0,0]}"#,
        )
        .unwrap();
        assert_eq!(load_from(&path).unwrap().scanned_at, 0);
    }
    /// Verifica que la caché ausente o dañada no impide continuar.
    #[test]
    fn missing_and_corrupt_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("summary.json");
        assert!(load_from(&path).is_none());
        fs::write(&path, b"{broken").unwrap();
        assert!(load_from(&path).is_none());
    }
    /// Verifica que se descartan cachés de versiones incompatibles.
    #[test]
    fn wrong_version_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("summary.json");
        save(
            &path,
            &ScanSummary {
                version: VERSION + 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(load_from(&path).is_none());
    }
}
