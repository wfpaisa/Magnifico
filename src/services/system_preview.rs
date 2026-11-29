//! Inventarios de paquetes de solo lectura compartidos por System y Overview.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

/// Enumera archivos de una ubicación del sistema para estimar los datos revisables.
fn files_in(dir: &Path, keep: impl Fn(&str) -> bool) -> Vec<(String, u64)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(String, u64)> = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            (meta.is_file() && keep(&name)).then_some((name, meta.len()))
        })
        .collect();
    files.sort();
    files
}

/// Ejecuta una consulta del sistema para construir una vista previa de limpieza.
fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Obtiene los paquetes instalados para distinguir versiones vigentes y archivos de caché
/// obsoletos.
fn pacman_installed() -> HashMap<String, String> {
    run("pacman", &["-Q"])
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (name, version) = line.split_once(' ')?;
            Some((name.to_string(), version.to_string()))
        })
        .collect()
}

/// Extrae paquete y versión de un archivo de caché para relacionarlo con el inventario
/// instalado.
fn package_file_version(file: &str) -> Option<(&str, String)> {
    let stem = &file[..file.find(".pkg.tar")?];
    let mut parts = stem.rsplitn(4, '-');
    let _arch = parts.next()?;
    let rel = parts.next()?;
    let ver = parts.next()?;
    let name = parts.next()?;
    Some((name, format!("{ver}-{rel}")))
}

/// Identifica archivos de caché de versiones que ya no están instaladas para ofrecer su
/// revisión.
fn pacman_unused(
    files: Vec<(String, u64)>,
    installed: &HashMap<String, String>,
) -> Vec<(String, u64)> {
    files
        .into_iter()
        .filter(|(file, _)| {
            package_file_version(file)
                .is_some_and(|(name, version)| installed.get(name) != Some(&version))
        })
        .collect()
}

/// Suma el tamaño de la caché de pacman para presentar su ocupación.
pub(crate) fn pacman_cache_bytes() -> u64 {
    let files = files_in(Path::new("/var/cache/pacman/pkg"), |name| {
        name.contains(".pkg.tar") && !name.ends_with(".sig")
    });
    pacman_unused(files, &pacman_installed())
        .iter()
        .map(|(_, bytes)| bytes)
        .sum()
}

/// Consulta los paquetes huérfanos para preparar una propuesta de limpieza revisable.
pub(crate) fn pacman_orphan_names() -> Vec<String> {
    run("pacman", &["-Qdtq"])
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|name| {
            !name.is_empty()
                && !name.starts_with('-')
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"@._+-".contains(&c))
        })
        .map(str::to_owned)
        .collect()
}

/// Consulta el tamaño instalado de paquetes para estimar el espacio de la propuesta.
pub(crate) fn pacman_installed_bytes(names: &[String]) -> u64 {
    if names.is_empty() {
        return 0;
    }
    let mut args = vec!["-Qi"];
    args.extend(names.iter().map(String::as_str));
    run("pacman", &args)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let value = line
                .strip_prefix("Installed Size")?
                .split_once(':')?
                .1
                .trim();
            let mut parts = value.split_whitespace();
            let n: f64 = parts.next()?.parse().ok()?;
            let factor = match parts.next()? {
                "B" => 1.,
                "KiB" => 1024.,
                "MiB" => 1048576.,
                "GiB" => 1073741824.,
                _ => return None,
            };
            Some((n * factor) as u64)
        })
        .sum()
}

/// Separa los componentes de una referencia Flatpak para relacionar aplicaciones, runtimes y
/// extensiones.
fn split_ref(reference: &str) -> Option<(&str, &str)> {
    let mut parts = reference.split('/');
    let id = parts.next()?;
    let _arch = parts.next()?;
    let branch = parts.next()?;
    Some((id, branch))
}

/// Detecta runtimes sin aplicaciones usuarias y sus extensiones de la misma rama; conserva
/// extensiones con rama propia o sin base para no proponer componentes aún necesarios.
pub(crate) fn flatpak_unused(apps: &[String], runtimes: &[String]) -> Vec<String> {
    let used: HashSet<(&str, &str)> = apps.iter().filter_map(|r| split_ref(r)).collect();
    let installed: Vec<(&str, &str)> = runtimes.iter().filter_map(|r| split_ref(r)).collect();
    let mut unused = Vec::new();
    for (reference, (id, branch)) in runtimes
        .iter()
        .zip(runtimes.iter().filter_map(|r| split_ref(r)))
    {
        let keep = if used.contains(&(id, branch)) {
            true
        } else if let Some(&(base, _)) = installed
            .iter()
            .filter(|(base, _)| {
                id.len() > base.len() && id.starts_with(base) && id[base.len()..].starts_with('.')
            })
            .max_by_key(|(base, _)| base.len())
        {
            let base_branches: Vec<&str> = installed
                .iter()
                .filter(|(b, _)| *b == base)
                .map(|(_, br)| *br)
                .collect();
            let of_base = base_branches
                .iter()
                .find(|br| branch == **br || branch.starts_with(&format!("{br}-")));
            match of_base {
                Some(br) => used.contains(&(base, br)),
                None => true,
            }
        } else {
            // Un runtime propiamente dicho se va; un complemento sin base
            // instalada (un tema, un controlador GL) se conserva.
            !(id.ends_with(".Platform") || id.ends_with(".Sdk"))
        };
        if !keep {
            unused.push(reference.clone());
        }
    }
    unused
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifica que los nombres de caché de pacman se interpretan correctamente.
    #[test]
    fn reads_pacman_file_names() {
        assert_eq!(
            package_file_version("lib32-foo-bar-1:2.0.1-3-x86_64.pkg.tar.zst"),
            Some(("lib32-foo-bar", "1:2.0.1-3".to_string()))
        );
        assert_eq!(package_file_version("notes.txt"), None);
    }

    /// Verifica que se conservan las versiones de paquetes instaladas al evaluar la caché.
    #[test]
    fn pacman_keeps_only_installed_versions() {
        let installed = HashMap::from([("foo".to_string(), "1.0-2".to_string())]);
        let files = vec![
            ("foo-1.0-2-x86_64.pkg.tar.zst".to_string(), 1),
            ("foo-0.9-1-x86_64.pkg.tar.zst".to_string(), 1),
            ("gone-1.0-1-any.pkg.tar.zst".to_string(), 1),
        ];
        let names: Vec<String> = pacman_unused(files, &installed)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(
            names,
            ["foo-0.9-1-x86_64.pkg.tar.zst", "gone-1.0-1-any.pkg.tar.zst"]
        );
    }

    /// Verifica que la detección de Flatpak sin uso respeta runtimes y extensiones.
    #[test]
    fn flatpak_unused_follows_runtimes_and_their_extensions() {
        let apps = vec!["org.gnome.Platform/x86_64/50".to_string()];
        let runtimes: Vec<String> = [
            "org.gnome.Platform/x86_64/49",
            "org.gnome.Platform/x86_64/50",
            "org.gnome.Platform.Locale/x86_64/49",
            "org.gnome.Platform.Locale/x86_64/50",
            "org.freedesktop.Platform/x86_64/25.08",
            "org.freedesktop.Platform.GL.default/x86_64/25.08-extra",
            "org.freedesktop.Platform.GL.nvidia-1-2/x86_64/1.4",
            "org.gtk.Gtk3theme.adw-gtk3-dark/x86_64/3.22",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(
            flatpak_unused(&apps, &runtimes),
            [
                "org.gnome.Platform/x86_64/49",
                "org.gnome.Platform.Locale/x86_64/49",
                "org.freedesktop.Platform/x86_64/25.08",
                "org.freedesktop.Platform.GL.default/x86_64/25.08-extra",
            ]
        );
    }
}
