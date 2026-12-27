use super::{
    app_leftovers::{AppLeftover, Status},
    storage_analyzer::{StorageNodeKind, TrashTarget},
};
use gio::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlatpakInstallation {
    User,
    System,
}
impl FlatpakInstallation {
    /// Indica la opción de ámbito de instalación para dirigir las órdenes al inventario
    /// correcto.
    fn flag(self) -> &'static str {
        match self {
            Self::User => "--user",
            Self::System => "--system",
        }
    }
}
#[derive(Clone, Debug)]
pub enum Removal {
    Flatpak {
        installation: FlatpakInstallation,
        id: String,
    },
    Snap(String),
    Native {
        manager: String,
        package: String,
        /// Paquetes que dependen de este y que pacman también debe quitar; se resuelven al
        /// confirmar para que el usuario los vea en la orden.
        dependents: Vec<String>,
    },
    Trash,
    Unavailable,
}
#[derive(Clone, Debug)]
pub struct InstalledApp {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    pub bytes: u64,
    pub data_bytes: u64,
    pub removal: Removal,
    pub targets: Vec<TrashTarget>,
    /// Cachés, ajustes y datos guardados; solo se retiran si el usuario lo acepta.
    pub data_targets: Vec<TrashTarget>,
}
impl InstalledApp {
    /// Obtiene el tamaño asociado a la aplicación para estimar el espacio de su desinstalación.
    pub fn size(&self) -> u64 {
        self.bytes.saturating_add(self.data_bytes)
    }
    /// Indica si la operación requiere privilegios para preparar la autorización
    /// correspondiente.
    pub fn admin(&self) -> bool {
        matches!(self.removal, Removal::Native { .. } | Removal::Snap(_))
            || matches!(
                &self.removal,
                Removal::Flatpak {
                    installation: FlatpakInstallation::System,
                    ..
                }
            )
    }
    /// Comprueba si la aplicación admite la operación ofrecida para evitar selecciones no
    /// ejecutables.
    pub fn selectable(&self) -> bool {
        !matches!(self.removal, Removal::Unavailable)
    }
    /// Identifica el origen de instalación para informar cómo se gestionará la aplicación.
    pub fn source(&self) -> &'static str {
        match self.removal {
            Removal::Flatpak {
                installation: FlatpakInstallation::User,
                ..
            } => "Flatpak (User)",
            Removal::Flatpak {
                installation: FlatpakInstallation::System,
                ..
            } => "Flatpak (System)",
            Removal::Snap(_) => "Snap",
            Removal::Native { .. } => "Native package",
            Removal::Trash => {
                if self.targets.iter().any(|t| is_appimage(&t.path)) {
                    "AppImage"
                } else {
                    "User launcher"
                }
            }
            Removal::Unavailable => "Removal unavailable",
        }
    }
    /// Construye la orden de desinstalación según el origen y el ámbito para retirar la
    /// aplicación seleccionada.
    pub fn command(&self) -> Option<Vec<String>> {
        let args: Vec<String> = match &self.removal {
            Removal::Flatpak { installation, id } => vec![
                "/usr/bin/flatpak".into(),
                installation.flag().into(),
                "uninstall".into(),
                "--noninteractive".into(),
                "-y".into(),
                "--".into(),
                id.clone(),
            ],
            Removal::Snap(id) => vec![
                "/usr/bin/snap".into(),
                "remove".into(),
                "--".into(),
                id.clone(),
            ],
            Removal::Native {
                manager,
                package,
                dependents,
            } => {
                let (program, flags) = match manager.as_str() {
                    "pacman" => ("/usr/bin/pacman", vec!["-R", "--noconfirm"]),
                    "dpkg" => ("/usr/bin/apt-get", vec!["remove", "-y"]),
                    "rpm" => {
                        if Path::new("/usr/bin/dnf").exists() {
                            ("/usr/bin/dnf", vec!["remove", "-y"])
                        } else {
                            ("/usr/bin/zypper", vec!["--non-interactive", "remove"])
                        }
                    }
                    _ => return None,
                };
                let mut args = vec![program.into()];
                args.extend(flags.into_iter().map(str::to_owned));
                args.push("--".into());
                args.push(package.clone());
                args.extend(dependents.iter().cloned());
                args
            }
            _ => return None,
        };
        if self.admin() {
            let mut prefixed = vec!["/usr/bin/pkexec".into()];
            prefixed.extend(args);
            Some(prefixed)
        } else {
            Some(args)
        }
    }
    /// Añade a la orden de pacman los paquetes que dependen del seleccionado (por ejemplo,
    /// los paquetes de idioma). Sin ellos, `pacman -R` rechaza la transacción y la
    /// desinstalación falla después de pedir la contraseña.
    pub fn resolve_dependents(&mut self) {
        let Removal::Native {
            manager,
            package,
            dependents,
        } = &mut self.removal
        else {
            return;
        };
        if manager != "pacman" {
            return;
        }
        // `--print` simula la transacción en cascada sin privilegios ni cambios.
        let Some(text) = output(
            "pacman",
            &["-Rc", "--print", "--print-format", "%n", "--", package],
        ) else {
            return;
        };
        *dependents = text
            .lines()
            .map(str::trim)
            .filter(|name| *name != package && valid_package(name))
            .map(str::to_owned)
            .collect();
    }
}
/// Ejecuta la consulta externa y recoge su salida para interpretar el inventario del sistema.
fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(format!("/usr/bin/{program}"))
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}
/// Construye un objetivo de desinstalación con su identidad y ámbito para presentarlo al
/// usuario.
fn target(path: &Path, bytes: u64) -> Option<TrashTarget> {
    collect_target(path, bytes, &AtomicBool::new(false))
}

fn collect_target(path: &Path, mut bytes: u64, cancel: &AtomicBool) -> Option<TrashTarget> {
    let m = fs::symlink_metadata(path).ok()?;
    if m.file_type().is_symlink() {
        return None;
    }
    let mut inventory = super::storage_analyzer::Inventory::new();
    let mut seen = HashSet::new();
    for e in walkdir::WalkDir::new(path)
        .same_file_system(true)
        .follow_root_links(false)
    {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let e = e.ok()?;
        let meta = e.metadata().ok()?;
        if m.is_dir() && meta.is_file() && seen.insert((meta.dev(), meta.ino())) {
            bytes += meta.len();
        }
        inventory.insert(
            e.path().to_owned(),
            super::storage_analyzer::Stamp::new(&meta),
        );
    }
    Some(TrashTarget {
        inventory: inventory.into(),
        path: path.into(),
        size: bytes,
        device: m.dev(),
        inode: m.ino(),
        kind: if m.is_dir() {
            StorageNodeKind::Directory
        } else {
            StorageNodeKind::File
        },
    })
}
/// Consulta propietarios y tamaños de todos los lanzadores en dos órdenes pacman para evitar
/// una consulta costosa por aplicación.
fn pacman_owners(paths: &[PathBuf]) -> Option<HashMap<PathBuf, (String, u64)>> {
    if !Path::new("/usr/bin/pacman").is_file() {
        return None;
    }
    let mut owners = HashMap::new();
    let paths: Vec<&str> = paths.iter().filter_map(|p| p.to_str()).collect();
    if paths.is_empty() {
        return Some(owners);
    }
    let run = |args: &[&str]| {
        // Las rutas sin propietario hacen fallar a pacman aunque siga listando las demás.
        Command::new("/usr/bin/pacman")
            .args(args)
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()
            .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let mut args = vec!["-Qo", "--"];
    args.extend(&paths);
    let mut packages: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for line in run(&args)?.lines() {
        if let Some((path, rest)) = line.split_once(" is owned by ") {
            if let Some(package) = rest.split_whitespace().next() {
                packages
                    .entry(package.to_owned())
                    .or_default()
                    .push(PathBuf::from(path));
            }
        }
    }
    if packages.is_empty() {
        return Some(owners);
    }
    let mut args = vec!["-Qi", "--"];
    args.extend(packages.keys().map(String::as_str));
    let mut sizes = HashMap::new();
    let mut name = None;
    for line in run(&args).unwrap_or_default().lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim() {
            "Name" => name = Some(value.trim().to_owned()),
            "Installed Size" => {
                if let Some(name) = name.take() {
                    sizes.insert(name, parse_size(value.trim()));
                }
            }
            _ => {}
        }
    }
    for (package, paths) in packages {
        let bytes = sizes.get(&package).copied().unwrap_or(0);
        for path in paths {
            owners.insert(path, (package.clone(), bytes));
        }
    }
    Some(owners)
}
/// Resuelve el paquete propietario para vincular una aplicación con su gestor de instalación.
fn owner(
    desktop: &Path,
    pacman: Option<&HashMap<PathBuf, (String, u64)>>,
) -> Option<(String, String, u64)> {
    if let Some(owners) = pacman {
        let (package, bytes) = owners.get(desktop)?.clone();
        return Some(("pacman".into(), package, bytes));
    }
    let path = desktop.to_str()?;
    if let Some(package) = output("pacman", &["-Qoq", "--", path]) {
        let bytes = output("pacman", &["-Qi", "--", &package])
            .and_then(|t| {
                t.lines().find_map(|l| {
                    l.strip_prefix("Installed Size")
                        .and_then(|l| l.split_once(':'))
                        .map(|(_, v)| parse_size(v.trim()))
                })
            })
            .unwrap_or(0);
        return Some(("pacman".into(), package, bytes));
    }
    if let Some(line) = output("dpkg-query", &["-S", path]) {
        let package = line.lines().next()?.split_once(": ")?.0.to_owned();
        let bytes = output("dpkg-query", &["-W", "-f=${Installed-Size}", &package])
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0)
            * 1024;
        return Some(("dpkg".into(), package, bytes));
    }
    if let Some(line) = output("rpm", &["-qf", "--qf", "%{NAME}\t%{SIZE}", path]) {
        let (package, size) = line.split_once('\t')?;
        return Some(("rpm".into(), package.into(), size.parse().unwrap_or(0)));
    }
    None
}
/// Interpreta una cantidad de almacenamiento para convertirla a bytes contabilizables.
fn parse_size(value: &str) -> u64 {
    let value = value.replace(',', ".");
    let split = value
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(value.len());
    let n = value[..split].parse::<f64>().unwrap_or(0.0);
    let factor = match value[split..].trim() {
        "kB" | "KB" => 1e3,
        "KiB" => 1024.,
        "MB" => 1e6,
        "MiB" => 1048576.,
        "GB" => 1e9,
        "GiB" => 1073741824.,
        "TB" => 1e12,
        _ => 1.,
    };
    (n * factor) as u64
}
/// Inventaría aplicaciones de los orígenes admitidos, conserva su ámbito y elimina duplicados
/// para ofrecer desinstalaciones revisables.
pub fn scan(home: &Path, data: &[AppLeftover], cancel: &AtomicBool) -> Vec<InstalledApp> {
    let mut apps = Vec::new();
    let mut ids = HashSet::new();
    for installation in [FlatpakInstallation::User, FlatpakInstallation::System] {
        let scope = installation.flag();
        if let Some(text) = output(
            "flatpak",
            &[scope, "list", "--app", "--columns=application,name,size"],
        ) {
            for line in text.lines() {
                let fields: Vec<_> = line.split('\t').collect();
                if fields.len() < 3
                    || !valid_package(fields[0])
                    || fields[0].split('.').any(str::is_empty)
                {
                    continue;
                }
                let id = fields[0].to_owned();
                apps.push(InstalledApp {
                    id: id.clone(),
                    name: fields[1].into(),
                    icon: Some(id.clone()),
                    bytes: parse_size(fields[2]),
                    data_bytes: 0,
                    removal: Removal::Flatpak {
                        installation,
                        id: id.clone(),
                    },
                    targets: vec![],
                    data_targets: vec![],
                });
                ids.insert(id);
            }
        }
    }
    if let Some(text) = output("snap", &["list"]) {
        for line in text.lines().skip(1) {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() < 3 {
                continue;
            }
            let id = fields[0];
            if !valid_package(id) || !fields[2].chars().all(|c| c.is_ascii_alphanumeric()) {
                continue;
            }
            let bytes = fs::metadata(format!("/var/lib/snapd/snaps/{id}_{}.snap", fields[2]))
                .map(|m| m.len())
                .unwrap_or(0);
            apps.push(InstalledApp {
                id: id.into(),
                name: id.into(),
                icon: Some(id.into()),
                bytes,
                data_bytes: 0,
                removal: Removal::Snap(id.into()),
                targets: vec![],
                data_targets: vec![],
            });
            ids.insert(id.into());
        }
    }
    let mut packages = HashSet::new();
    let mut images = HashSet::new();
    let infos = gio::AppInfo::all();
    let launchers: Vec<PathBuf> = infos
        .iter()
        .filter_map(|info| info.downcast_ref::<gio::DesktopAppInfo>()?.filename())
        .filter(|path| !path.starts_with(home))
        .collect();
    let pacman = pacman_owners(&launchers);
    for info in infos {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Some(desktop) = info.downcast_ref::<gio::DesktopAppInfo>() else {
            continue;
        };
        if desktop.is_hidden() || desktop.is_nodisplay() {
            continue;
        }
        let Some(path) = desktop.filename() else {
            continue;
        };
        let id = desktop
            .id()
            .unwrap_or_default()
            .trim_end_matches(".desktop")
            .to_string();
        if ids.contains(&id)
            || desktop
                .string("X-Flatpak")
                .is_some_and(|s| ids.contains(s.as_str()))
            || desktop
                .string("X-SnapInstanceName")
                .is_some_and(|s| ids.contains(s.as_str()))
        {
            continue;
        }
        let mut app = InstalledApp {
            id,
            name: info.name().to_string(),
            icon: info
                .icon()
                .and_then(|i| i.to_string())
                .map(|s| s.to_string()),
            bytes: 0,
            data_bytes: 0,
            removal: Removal::Unavailable,
            targets: vec![],
            data_targets: vec![],
        };
        if path.starts_with(home)
            && path.starts_with(
                dirs::data_local_dir()
                    .unwrap_or_else(|| home.join(".local/share"))
                    .join("applications"),
            )
        {
            app.removal = Removal::Trash;
            // Solo el lanzador y un AppImage nombrado explícitamente pertenecen a la
            // entrada desktop. Nunca inferir un ejecutable o directorio arbitrario.
            if let Some(t) = target(&path, fs::metadata(&path).map(|m| m.len()).unwrap_or(0)) {
                app.bytes += t.size;
                app.targets.push(t);
            }
            if let Some(exec) = desktop
                .string("Exec")
                .and_then(|s| glib::shell_parse_argv(s).ok())
                .and_then(|a| a.first().map(PathBuf::from))
            {
                if is_appimage(&exec)
                    && exec.starts_with(home)
                    && exec.is_file()
                    && images.insert(exec.clone())
                {
                    if let Some(t) =
                        target(&exec, fs::metadata(&exec).map(|m| m.len()).unwrap_or(0))
                    {
                        app.bytes += t.size;
                        app.targets.push(t);
                    }
                }
            }
            if app.targets.is_empty() {
                app.removal = Removal::Unavailable;
            }
        } else if let Some((manager, package, bytes)) = owner(&path, pacman.as_ref()) {
            if !valid_package(&package) || !packages.insert((manager.clone(), package.clone())) {
                continue;
            }
            app.bytes = bytes;
            app.removal = Removal::Native {
                manager,
                package,
                dependents: vec![],
            };
        }
        apps.push(app);
    }
    for root in [
        home.join("Applications"),
        home.join(".local/bin"),
        home.join("Downloads"),
        home.join("AppImages"),
    ] {
        for entry in walkdir::WalkDir::new(root)
            .max_depth(3)
            .follow_links(false)
            .into_iter()
            .flatten()
        {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let path = entry.path();
            if !entry.file_type().is_file() || !is_appimage(path) || !images.insert(path.into()) {
                continue;
            }
            if let Some(t) = target(path, entry.metadata().map(|m| m.len()).unwrap_or(0)) {
                apps.push(InstalledApp {
                    id: path.display().to_string(),
                    name: path
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into(),
                    icon: None,
                    bytes: t.size,
                    data_bytes: 0,
                    removal: Removal::Trash,
                    targets: vec![t],
                    data_targets: vec![],
                });
            }
        }
    }
    assign_data(&mut apps, data, home, cancel);
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

fn assign_data(apps: &mut [InstalledApp], data: &[AppLeftover], home: &Path, cancel: &AtomicBool) {
    // Los alias agrupan restos, pero no acreditan la propiedad de los datos.
    let mut owners = HashMap::new();
    for (index, app) in apps.iter().enumerate() {
        for name in [&app.id, &app.name] {
            let key = name.trim_end_matches(".desktop").to_lowercase();
            owners
                .entry(key)
                .and_modify(|owner| {
                    if *owner != Some(index) {
                        *owner = None;
                    }
                })
                .or_insert(Some(index));
        }
    }
    let mut claimed = HashSet::new();
    for (index, app) in apps.iter_mut().enumerate() {
        for location in data
            .iter()
            .filter(|l| l.status == Status::Installed)
            .flat_map(|l| &l.locations)
        {
            let path = &location.target.path;
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let key = name.trim_start_matches('.').to_lowercase();
            if key != "jetbrains"
                && location.complete
                && owners.get(&key) == Some(&Some(index))
                && claimed.insert(path.clone())
            {
                app.data_bytes += location.target.size;
                app.data_targets.push(location.target.clone());
            }
        }
        // Los datos de Flatpak pueden no aparecer en el índice conservador de restos.
        if let Removal::Flatpak { id, .. } = &app.removal {
            let path = home.join(".var/app").join(id);
            if owners.get(&id.to_lowercase()) == Some(&Some(index))
                && !claimed.contains(&path)
                && path.is_dir()
            {
                if let Some(t) = collect_target(&path, 0, cancel) {
                    claimed.insert(path);
                    app.data_bytes += t.size;
                    app.data_targets.push(t);
                }
            }
        }
    }
}
/// Reconoce archivos AppImage para incluir aplicaciones portables en el inventario.
fn is_appimage(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("appimage"))
}
/// Valida el identificador de paquete antes de incorporarlo a una orden de desinstalación.
fn valid_package(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-._:@".contains(c))
}
/// Los comandos se ejecutan sin shell; los datos solo se mueven tras una desinstalación
/// exitosa.
pub struct UninstallOutcome {
    pub update: super::removal_update::RemovalUpdate,
    pub errors: Vec<String>,
    /// Archivos que no cupieron en la papelera porque el disco está lleno.
    pub no_space: Vec<(PathBuf, super::TrashTarget)>,
}

/// Ejecuta la desinstalación de los objetivos seleccionados y comunica el avance y los fallos
/// individuales.
pub fn uninstall_with_progress(
    home: &Path,
    app: &InstalledApp,
    include_data: bool,
    method: crate::models::RemovalMethod,
    progress: Option<&super::CleanProgress>,
) -> Result<UninstallOutcome, String> {
    if progress.is_some_and(|p| p.cancelled.load(Ordering::Relaxed)) {
        return Err(crate::i18n::tr("Cleaning cancelled."));
    }
    let managed = app.command().is_some();
    if super::simulation::active() {
        super::simulation::prepare(progress)?;
    } else if let Some(args) = app.command() {
        let out = Command::new(&args[0])
            .args(&args[1..])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_owned();
            // pkexec sale con 126 si se cierra el diálogo y con 127 si no se autoriza.
            return Err(match out.status.code() {
                Some(126 | 127) if args[0].ends_with("/pkexec") => {
                    crate::i18n::tr("Authorization was cancelled or denied")
                }
                _ if stderr.is_empty() => out.status.to_string(),
                _ => stderr,
            });
        }
    } else if !matches!(app.removal, Removal::Trash) {
        return Err(crate::i18n::tr("Removal unavailable"));
    }
    if let Some(progress) = progress.filter(|_| app.command().is_some()) {
        progress
            .bytes_done
            .fetch_add(app.bytes, std::sync::atomic::Ordering::Relaxed);
    }
    let mut targets = app.targets.clone();
    if include_data {
        targets.extend(app.data_targets.iter().cloned());
    }
    let mut result = super::remove_with_progress(home, &targets, method, progress);
    let no_space = std::mem::take(&mut result.no_space);
    let mut update = super::removal_update::RemovalUpdate::from(&result);
    if managed || (result.failed.is_empty() && no_space.is_empty()) {
        update.uninstalled.push(app.id.clone());
    }
    if managed {
        update.freed_bytes = update.freed_bytes.saturating_add(app.bytes);
    }
    Ok(UninstallOutcome {
        update,
        errors: result
            .failed
            .iter()
            .map(|(path, error)| format!("{}: {error}", path.display()))
            .collect(),
        no_space,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    /// Verifica que el inventario deduplica AppImages y conserva el ámbito de sus lanzadores.
    #[test]
    fn user_inventory_deduplicates_appimages_and_keeps_launcher_scope() {
        if std::env::var_os("MAGNIFICO_UNINSTALL_FIXTURE").is_none() {
            let home = tempfile::tempdir().unwrap();
            let out = Command::new(std::env::current_exe().unwrap())
                .env("MAGNIFICO_UNINSTALL_FIXTURE", "1")
                .env("HOME", home.path())
                .env("XDG_DATA_HOME", home.path().join(".local/share"))
                .env("XDG_DATA_DIRS", home.path().join("empty"))
                .args(["--exact", "services::app_uninstall::tests::user_inventory_deduplicates_appimages_and_keeps_launcher_scope", "--nocapture"])
                .output().unwrap();
            assert!(
                out.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        let home = dirs::home_dir().unwrap();
        let desktop = home.join(".local/share/applications");
        fs::create_dir_all(&desktop).unwrap();
        fs::create_dir_all(home.join("Applications")).unwrap();
        let image = home.join("Applications/Test App.AppImage");
        fs::write(&image, b"test application").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&image, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(
            desktop.join("test.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=Test App\nExec=\"{}\"\n",
                image.display()
            ),
        )
        .unwrap();
        fs::write(
            desktop.join("launcher.desktop"),
            "[Desktop Entry]\nType=Application\nName=Launcher Only\nExec=/usr/bin/true\n",
        )
        .unwrap();
        fs::write(
            desktop.join("hidden.desktop"),
            "[Desktop Entry]\nType=Application\nName=Hidden App\nHidden=true\nExec=/usr/bin/true\n",
        )
        .unwrap();
        let apps = scan(&home, &[], &AtomicBool::new(false));
        let images: Vec<_> = apps
            .iter()
            .filter(|a| a.targets.iter().any(|t| t.path == image))
            .collect();
        assert_eq!(
            images.len(),
            1,
            "the AppImage and its launcher share one card"
        );
        assert_eq!(images[0].targets.len(), 2);
        assert_eq!(
            images[0].bytes,
            images[0].targets.iter().map(|t| t.size).sum::<u64>()
        );
        let launcher = apps.iter().find(|a| a.name == "Launcher Only").unwrap();
        assert!(launcher.selectable());
        assert_eq!(launcher.source(), "User launcher");
        assert_eq!(launcher.targets.len(), 1);
        assert_eq!(launcher.targets[0].path, desktop.join("launcher.desktop"));
        assert!(!apps.iter().any(|a| a.name == "Hidden App"));
    }
    /// Verifica que las aplicaciones Flatpak conservan su ámbito y sus permisos.
    #[test]
    fn flatpak_user_and_system_keep_their_installation_and_permissions() {
        for installation in [FlatpakInstallation::User, FlatpakInstallation::System] {
            let app = InstalledApp {
                id: "org.test.App".into(),
                name: "Test".into(),
                icon: None,
                bytes: 1,
                data_bytes: 2,
                removal: Removal::Flatpak {
                    installation,
                    id: "org.test.App".into(),
                },
                targets: vec![],
                data_targets: vec![],
            };
            let command = app.command().unwrap();
            let system = installation == FlatpakInstallation::System;
            assert_eq!(app.admin(), system);
            assert_eq!(command[0] == "/usr/bin/pkexec", system);
            assert!(command.contains(&installation.flag().to_owned()));
            assert!(!command.contains(&if system { "--user" } else { "--system" }.to_owned()));
            assert_eq!(
                app.source(),
                if system {
                    "Flatpak (System)"
                } else {
                    "Flatpak (User)"
                }
            );
        }
    }
    /// Verifica que los tamaños y argumentos de paquete se interpretan y validan correctamente.
    #[test]
    fn sizes_and_package_arguments() {
        assert_eq!(parse_size("1.5 GB"), 1_500_000_000);
        assert_eq!(parse_size("12.0 MiB"), 12 * 1048576);
        assert!(!valid_package("--root=/"));
        assert!(!valid_package("a\nb"));
        assert!(valid_package("libfoo:amd64"));
        let app = InstalledApp {
            id: "x".into(),
            name: "X".into(),
            icon: None,
            bytes: 0,
            data_bytes: 0,
            removal: Removal::Native {
                manager: "dpkg".into(),
                package: "test".into(),
                dependents: vec![],
            },
            targets: vec![],
            data_targets: vec![],
        };
        assert_eq!(
            app.command().unwrap(),
            [
                "/usr/bin/pkexec",
                "/usr/bin/apt-get",
                "remove",
                "-y",
                "--",
                "test"
            ]
        );
    }

    #[test]
    fn aliases_do_not_assign_another_apps_configuration() {
        use crate::services::app_leftovers::{Confidence, Location};
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path();
        let mut apps: Vec<_> = [
            ("codium", "VSCodium"),
            ("code", "Visual Studio Code"),
            ("idea", "IntelliJ IDEA"),
            ("pycharm", "PyCharm"),
        ]
        .into_iter()
        .map(|(id, name)| InstalledApp {
            id: id.into(),
            name: name.into(),
            icon: None,
            bytes: 0,
            data_bytes: 0,
            targets: vec![],
            data_targets: vec![],
            removal: Removal::Trash,
        })
        .collect();
        let locations = ["VSCodium", "Code", "JetBrains"].map(|name| {
            let path = home.join(".config").join(name);
            fs::create_dir_all(&path).unwrap();
            Location {
                target: target(&path, 10).unwrap(),
                complete: true,
                modified: None,
            }
        });
        let data = AppLeftover {
            key: "code".into(),
            name: "Code".into(),
            icon: None,
            status: Status::Installed,
            confidence: Confidence::High,
            removed_on: None,
            locations: locations.into(),
        };
        assign_data(&mut apps, &[data], home, &AtomicBool::new(false));
        for (app, name) in apps.iter().zip(["VSCodium", "Code"]) {
            assert_eq!(app.data_targets.len(), 1);
            assert!(app.data_targets[0].path.ends_with(name));
        }
        assert!(apps[2..].iter().all(|a| a.data_targets.is_empty()));
    }
}
