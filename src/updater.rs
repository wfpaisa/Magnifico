//! Consulta GitHub fuera del hilo gráfico. Sólo instala archivos con firma válida.
use crate::{services::simulation, storage::Storage, ui::MainWindow, VERSION};
use gtk4::{glib, subclass::prelude::ObjectSubclassIsExt};
use libadwaita::{self as adw, prelude::*};
use semver::Version;
use std::{path::PathBuf, process::Command, sync::Arc, time::Duration};
const KEY: &[u8] = include_bytes!("../data/update-public.pem");
const RELEASES: &str = "https://github.com/wfpaisa/Magnifico/releases/latest";
type Result<T> = std::result::Result<T, &'static str>;

fn simulated() -> Option<String> {
    simulation::active()
        .then(|| std::env::var("MAGNIFICO_UPDATE_SIM").unwrap_or_else(|_| "latest".into()))
}
fn newer(tag: &str, current: &str) -> bool {
    let Ok(v) = Version::parse(tag) else {
        return false;
    };
    v.pre.is_empty() && v.build.is_empty() && Version::parse(current).is_ok_and(|old| v > old)
}
fn latest() -> Result<Option<String>> {
    if let Some(mode) = simulated() {
        return match mode.as_str() {
            "offline" => Err("Sin conexión (simulación)"),
            "latest" => Ok(None),
            _ => Ok(Some("99.0.0".into())),
        };
    }
    let response = Command::new("curl")
        .args([
            "-q",
            "-fsS",
            "--max-time",
            "15",
            "--max-filesize",
            "2097152",
            "-A",
            "Magnifico",
            "https://api.github.com/repos/wfpaisa/Magnifico/releases/latest",
        ])
        .output()
        .map_err(|_| "Falta curl")?;
    if !response.status.success() {
        return Err("No se pudo consultar GitHub");
    }
    #[derive(serde::Deserialize)]
    struct Release {
        tag_name: String,
        draft: bool,
        prerelease: bool,
    }
    let r: Release = serde_json::from_slice(&response.stdout).map_err(|_| "Respuesta inválida")?;
    let tag = r.tag_name.strip_prefix('v').ok_or("Etiqueta inválida")?;
    Version::parse(tag).map_err(|_| "Versión inválida")?;
    Ok((!r.draft && !r.prerelease && newer(tag, VERSION)).then(|| tag.into()))
}
fn executable() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|_| "Instalación desconocida")?;
    if let (Some(dir), Some(image)) = (std::env::var_os("APPDIR"), std::env::var_os("APPIMAGE")) {
        if exe.starts_with(dir) {
            return Ok(image.into());
        }
    }
    Ok(exe)
}
fn phase(dir: &std::path::Path, version: &str, action: &str) -> Result<()> {
    if let Some(mode) = simulated() {
        std::thread::sleep(Duration::from_millis(if mode == "slow" {
            5000
        } else {
            850
        }));
        return match (mode.as_str(), action) {
            ("corrupt", "download") => Err("Firma inválida (simulación)"),
            ("error", "install") => Err("Error de instalación (simulación)"),
            _ => Ok(()),
        };
    }
    if KEY.is_empty() {
        return Err("Esta compilación no incluye la clave de firma. Usa Ver novedades.");
    }
    std::fs::write(dir.join("key.pem"), KEY).map_err(|_| "Error de escritura")?;
    let status = Command::new("/bin/bash")
        .current_dir(dir)
        .args([
            "-c",
            include_str!("../scripts/update.sh"),
            "update",
            action,
            version,
        ])
        .arg(executable()?)
        .status()
        .map_err(|_| "Falta Bash")?;
    match status.code() {
        Some(0) => Ok(()),
        Some(10) => Err("Usa tu gestor de paquetes o consulta Ver novedades"),
        Some(11) => Err("No se pudo validar la firma o el archivo"),
        _ if action == "download" => {
            Err("Descarga fallida. Comprueba la conexión y la firma del release.")
        }
        _ => Err("Instalación cancelada o fallida"),
    }
}
enum Event {
    Auto,
    Check,
    Update,
}
pub fn group(
    window: &MainWindow,
    storage: Arc<Storage>,
    badge: gtk4::Button,
    version_label: gtk4::Label,
) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Actualizaciones")
        .build();
    let settings = storage.get_settings();
    for (download, title, active) in [
        (
            false,
            "Buscar automáticamente cada 24 horas",
            settings.automatic_updates,
        ),
        (
            true,
            "Descargar actualizaciones automáticamente",
            settings.download_updates,
        ),
    ] {
        let switch = adw::SwitchRow::builder()
            .title(title)
            .active(active)
            .build();
        let store = storage.clone();
        switch.connect_active_notify(move |s| {
            if !simulation::active() {
                if let Err(e) = store.update_settings(|p| {
                    if download {
                        p.download_updates = s.is_active()
                    } else {
                        p.automatic_updates = s.is_active()
                    }
                }) {
                    tracing::warn!("{e}")
                }
            }
        });
        group.add(&switch);
    }
    let row = adw::ActionRow::builder()
        .title(format!("Magnífico {VERSION}"))
        .build();
    let spinner = gtk4::Spinner::new();
    let check = gtk4::Button::with_label("Buscar");
    let update = gtk4::Button::with_label("Actualizar");
    update.add_css_class("suggested-action");
    update.set_visible(false);
    let notes = gtk4::LinkButton::with_label(RELEASES, "Ver novedades");
    for b in [&check, &update, notes.upcast_ref()] {
        b.set_valign(gtk4::Align::Center);
        row.add_suffix(b)
    }
    row.add_prefix(&spinner);
    group.add(&row);
    let (tx, rx) = async_channel::bounded(1);
    let sender = tx.clone();
    check.connect_clicked(move |_| {
        let _ = sender.try_send(Event::Check);
    });
    let sender = tx.clone();
    update.connect_clicked(move |_| {
        let _ = sender.try_send(Event::Update);
    });
    let _ = tx.try_send(Event::Auto);
    let owner = group.downgrade();
    glib::timeout_add_seconds_local(3600, move || {
        if owner.upgrade().is_none() {
            tx.close();
            return glib::ControlFlow::Break;
        }
        let _ = tx.try_send(Event::Auto);
        glib::ControlFlow::Continue
    });
    let weak = window.downgrade();
    glib::spawn_future_local(async move {
        let mut available = None;
        let mut ready: Option<tempfile::TempDir> = None;
        while let Ok(event) = rx.recv().await {
            let Some(window) = weak.upgrade() else { break };
            let manual = matches!(event, Event::Update);
            let auto = matches!(event, Event::Auto);
            let p = storage.get_settings();
            if auto && !p.automatic_updates && !simulation::active() {
                continue;
            }
            check.set_sensitive(false);
            update.set_sensitive(false);
            spinner.start();
            let result: Result<()> = async {
                if !manual {
                    let now = chrono::Utc::now().timestamp();
                    let cached =
                        auto && !simulation::active() && (0..86400).contains(&(now - p.update_checked));
                    let next = if cached {
                        p.update_version.filter(|v| newer(v, VERSION))
                    } else {
                        row.set_subtitle("Buscando actualizaciones…");
                        let response = crate::runtime()
                            .spawn_blocking(latest)
                            .await
                            .map_err(|_| "Consulta interrumpida")?;
                        if auto && response.is_err() && !simulation::active() {
                            row.set_subtitle("Comprobación pendiente");
                            return Ok(());
                        }
                        let next = response?;
                        if !simulation::active() {
                            let _ = storage.update_settings(|s| {
                                s.update_checked = now;
                                s.update_version = next.clone()
                            });
                        }
                        next
                    };
                    if next != available {
                        ready = None
                    }
                    available = next;
                    if let Some(v) = &available {
                        version_label.set_text(&format!("Magnífico {v}"));
                    }
                    badge.set_visible(available.is_some());
                    update.set_visible(available.is_some());
                    if available.is_none() {
                        let time =
                            chrono::DateTime::from_timestamp(if cached { p.update_checked } else { now }, 0)
                                .unwrap_or_default()
                                .with_timezone(&chrono::Local);
                        row.set_subtitle(&format!("Al día · {}", time.format("%d/%m %H:%M")));
                        return Ok(());
                    }
                }
                let Some(version) = available.clone() else {
                    return Ok(());
                };
                row.set_subtitle(&format!("Disponible {version}"));
                if KEY.is_empty() && !simulation::active() {
                    update.set_visible(false);
                    row.set_subtitle(&format!(
                        "{version} disponible · Instalación manual desde Ver novedades"
                    ));
                    return Ok(());
                }
                if manual {
                    if window.operation_is_running() {
                        return Err("Espera a que termine la operación actual");
                    }
                    let dialog=adw::AlertDialog::builder().heading(format!("¿Actualizar a Magnífico {version}?"))
            .body("Se instalará el binario publicado en GitHub. Si compilaste una versión local, será reemplazada.").build();
                    dialog.add_response("cancel", "Más tarde");
                    dialog.add_response("yes", "Actualizar");
                    dialog.set_close_response("cancel");
                    dialog.set_response_appearance("yes", adw::ResponseAppearance::Suggested);
                    if dialog.choose_future(&window).await != "yes" {
                        return Ok(());
                    }
                } else if !p.download_updates || ready.is_some() {
                    return Ok(());
                }
                if ready.is_none() {
                    row.set_subtitle("Descargando y verificando…");
                    let v = version.clone();
                    ready = Some(
                        crate::runtime()
                            .spawn_blocking(move || {
                                let dir =
                                    tempfile::tempdir().map_err(|_| "Error al crear directorio temporal")?;
                                phase(dir.path(), &v, "download")?;
                                Ok::<_, &str>(dir)
                            })
                            .await
                            .map_err(|_| "Descarga interrumpida")??,
                    );
                }
                row.set_subtitle(&format!("{version} lista para instalar"));
                if !manual {
                    return Ok(());
                }
                if window.operation_is_running() {
                    return Err("Espera a que termine la operación actual");
                }
                window.imp().updating.set(true);
                window.set_sensitive(false);
                row.set_subtitle("Instalando…");
                let dir = ready.take().unwrap();
                let outcome = crate::runtime()
                    .spawn_blocking(move || phase(dir.path(), &version, "install"))
                    .await;
                window.set_sensitive(true);
                window.imp().updating.set(false);
                outcome.map_err(|_| "Instalación interrumpida")??;
                row.set_subtitle(if simulation::active() {
                    "Simulación completada sin cambios"
                } else {
                    "Actualización instalada. Reinicia Magnífico."
                });
                update.set_visible(false);
                badge.set_visible(false);
                Ok(())
            }.await;
            spinner.stop();
            if let Err(e) = result {
                row.set_subtitle(e)
            }
            if result.is_ok() && manual && !update.is_visible() && !simulation::active() {
                break;
            }
            check.set_sensitive(true);
            update.set_sensitive(true);
        }
    });
    group
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_only() {
        assert!(newer("1.0.10", "1.0.9"));
        for v in ["1.0.9", "1.0.8", "2.0.0-beta", "2.0.0+local", "../bad"] {
            assert!(!newer(v, "1.0.9"))
        }
    }
}
