//! Retirada de paquetes de núcleo sustituidos.
//!
//! Esto nunca ejecuta un `autoremove` indiscriminado, y lo hace a propósito. El
//! autoremove genérico retira *todos* los paquetes de los que nada depende
//! actualmente, lo que en un sistema real suele incluir cosas que el usuario
//! instaló como dependencia y ahora usa directamente — y no tiene concepto de
//! "conservar N núcleos". En su lugar se pide a cada gestor de paquetes admitido
//! que liste sus núcleos instalados, la lista se filtra aquí, y solo nombres de
//! paquetes explícitos se entregan jamás a una orden de retirada privilegiada.
//!
//! Dos núcleos están protegidos sin condiciones, sea cual sea el número a conservar:
//!   * el núcleo en ejecución (`uname -r`), para que la máquina siga arrancable;
//!   * el núcleo instalado más nuevo, que es el que usará el próximo arranque tras
//!     una actualización en la que aún no se ha reiniciado.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

/// El gestor de paquetes que posee los paquetes de núcleo en este sistema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KernelManager {
    /// Fedora, RHEL y derivados.
    Dnf,
    /// Debian, Ubuntu y derivados.
    Apt,
    /// Arch y derivados: solo hay un núcleo por paquete, nada que podar.
    Pacman,
    /// openSUSE.
    Zypper,
}

/// Un núcleo instalado, agrupado por su versión en lugar de por paquete: un solo
/// núcleo de Fedora se reparte entre `kernel`, `kernel-core`, `kernel-modules` y
/// demás, y deben retirarse juntos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledKernel {
    /// Versión del núcleo tal como la informa el gestor de paquetes, p. ej. `6.8.5-301.fc40.x86_64`.
    pub version: String,
    /// Cada paquete perteneciente a esta versión, en orden de retirada.
    pub packages: Vec<String>,
    /// Verdadero cuando este es el núcleo arrancado actualmente.
    pub running: bool,
}

/// Qué haría una limpieza, para mostrarlo antes de ejecutar nada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelPlan {
    pub manager: KernelManager,
    /// Núcleos que se retirarían, del más viejo al más nuevo.
    pub removable: Vec<InstalledKernel>,
    /// Núcleos que se conservan, del más nuevo al más viejo: el en ejecución, el más
    /// nuevo y cuantos preserve el número a conservar.
    pub retained: Vec<InstalledKernel>,
    /// Por qué no puede retirarse nada, cuando `removable` está vacío.
    pub note: Option<String>,
}

impl KernelPlan {
    /// Reúne los paquetes de una versión de núcleo para tratarlos como una unidad de retirada.
    pub fn packages(&self) -> Vec<String> {
        self.removable
            .iter()
            .flat_map(|kernel| kernel.packages.iter().cloned())
            .collect()
    }

    /// Resume el plan de núcleos para explicar qué versiones se conservarán y cuáles se
    /// retirarían.
    pub fn summary(&self) -> String {
        if let Some(note) = &self.note {
            return note.clone();
        }
        let mut lines = Vec::new();
        for kernel in &self.removable {
            lines.push(format!(
                "• {} ({} packages)",
                kernel.version,
                kernel.packages.len()
            ));
        }
        let kept: Vec<String> = self
            .retained
            .iter()
            .map(|k| {
                if k.running {
                    format!("{} (running)", k.version)
                } else {
                    k.version.clone()
                }
            })
            .collect();
        format!(
            "Remove {} kernel version(s):\n{}\n\nKeeping: {}",
            self.removable.len(),
            lines.join("\n"),
            kept.join(", ")
        )
    }
}

/// Localiza un gestor disponible para consultar o retirar paquetes de núcleos.
fn find_command(command: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
        .iter()
        .map(|dir| Path::new(dir).join(command))
        .find(|path| path.is_file())
}

/// Identifica el gestor de núcleos y comprueba pacman antes que RPM para no confundir una
/// utilidad RPM instalada en Arch con su gestor de paquetes.
pub fn detect_manager() -> Option<KernelManager> {
    if find_command("pacman").is_some() {
        return Some(KernelManager::Pacman);
    }
    if find_command("apt-get").is_some() && find_command("dpkg-query").is_some() {
        return Some(KernelManager::Apt);
    }
    if find_command("zypper").is_some() {
        return Some(KernelManager::Zypper);
    }
    if find_command("dnf").is_some() {
        return Some(KernelManager::Dnf);
    }
    None
}

/// Obtiene la versión del núcleo en ejecución para excluirla siempre de la retirada.
fn running_release() -> String {
    Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// Compara los componentes numéricos de versiones para ordenar núcleos sin depender del orden
/// lexicográfico.
pub fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let nums = |s: &str| -> Vec<u64> {
        s.split(|c: char| !c.is_ascii_digit())
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse::<u64>().ok())
            .collect()
    };
    let (na, nb) = (nums(a), nums(b));
    for i in 0..na.len().max(nb.len()) {
        let va = na.get(i).copied().unwrap_or(0);
        let vb = nb.get(i).copied().unwrap_or(0);
        match va.cmp(&vb) {
            std::cmp::Ordering::Equal => {}
            other => return other,
        }
    }
    a.cmp(b)
}

/// Conserva las versiones más recientes según el límite y siempre mantiene el núcleo activo y
/// el más nuevo para no comprometer el arranque.
pub fn plan_removal(
    manager: KernelManager,
    mut kernels: Vec<InstalledKernel>,
    keep: u32,
) -> KernelPlan {
    // Del más nuevo al más viejo.
    kernels.sort_by(|a, b| compare_versions(&b.version, &a.version));

    if manager == KernelManager::Pacman {
        return KernelPlan {
            manager,
            removable: Vec::new(),
            retained: kernels,
            note: Some(
                "Arch-based systems install a single package per kernel series, so no \
                 superseded kernel packages accumulate. Nothing to remove."
                    .to_string(),
            ),
        };
    }

    let keep = keep.max(1) as usize;
    let mut removable = Vec::new();
    let mut retained = Vec::new();

    for (index, kernel) in kernels.into_iter().enumerate() {
        // el índice 0 es el núcleo más nuevo y siempre está protegido, igual que
        // el núcleo arrancado actualmente.
        let protected = index == 0 || kernel.running || index < keep;
        if protected {
            retained.push(kernel);
        } else {
            removable.push(kernel);
        }
    }

    // Del más viejo al más nuevo, para que la salida de la retirada se lea en orden
    // cronológico.
    removable.reverse();

    let note = if removable.is_empty() {
        Some(format!(
            "No superseded kernels to remove: {} installed, keeping {}.",
            retained.len(),
            keep
        ))
    } else {
        None
    };

    KernelPlan {
        manager,
        removable,
        retained,
        note,
    }
}

/// Agrupa por versión los paquetes marcados por RPM como instalables en paralelo para no
/// confundir paquetes de macros con núcleos.
pub fn parse_rpm_kernels(output: &str, running: &str) -> Vec<InstalledKernel> {
    let mut by_version: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in output.lines() {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(version)) = (parts.next(), parts.next()) else {
            continue;
        };
        // `kernel-headers` es compartido en lugar de install-only y rompería
        // compilaciones si se retirara por versión; rpm no lo marca como
        // installonly, pero se protege igualmente por si una vía alternativa
        // lo aporta.
        if name.contains("headers") || name.contains("firmware") || name.contains("macros") {
            continue;
        }
        by_version
            .entry(version.to_string())
            .or_default()
            .push(format!("{name}-{version}"));
    }

    by_version
        .into_iter()
        .map(|(version, mut packages)| {
            packages.sort();
            InstalledKernel {
                running: !running.is_empty() && version == running,
                version,
                packages,
            }
        })
        .collect()
}

/// Agrupa únicamente versiones con paquetes linux-image y deja las cabeceras fuera para no
/// inventar núcleos ni retirar cabeceras que aún necesita el activo.
pub fn parse_dpkg_kernels(output: &str, running: &str) -> Vec<InstalledKernel> {
    // Primero el prefijo más largo, para que `linux-modules-extra-` no se lea como
    // `linux-modules-` con versión `extra-...`.
    const KERNEL_PREFIXES: [&str; 3] = ["linux-image-", "linux-modules-extra-", "linux-modules-"];

    let mut by_version: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut with_image: BTreeSet<String> = BTreeSet::new();
    for line in output.lines() {
        let mut parts = line.split('\t');
        let (Some(name), Some(status)) = (parts.next(), parts.next()) else {
            continue;
        };
        if !status.contains("installed") || status.contains("not-installed") {
            continue;
        }
        let Some(prefix) = KERNEL_PREFIXES.iter().find(|p| name.starts_with(**p)) else {
            continue;
        };
        let release = &name[prefix.len()..];
        // Los metapaquetes como `linux-image-generic` o `linux-image-amd64`
        // no llevan versión y jamás deben retirarse: son lo que atrae a los
        // núcleos futuros.
        if !release.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        // `linux-modules-extra-6.8.0-40-generic` y
        // `linux-image-6.8.0-40-generic` comparten la versión `6.8.0-40-generic`.
        if *prefix == "linux-image-" {
            with_image.insert(release.to_string());
        }
        by_version
            .entry(release.to_string())
            .or_default()
            .push(name.to_string());
    }

    by_version
        .into_iter()
        .filter(|(version, _)| with_image.contains(version))
        .map(|(version, mut packages)| {
            packages.sort();
            InstalledKernel {
                running: !running.is_empty() && version == running,
                version,
                packages,
            }
        })
        .collect()
}

/// Consulta los núcleos instalados y aplica la política de conservación para preparar una
/// retirada revisable.
pub fn build_plan(keep: u32) -> Result<KernelPlan, String> {
    let Some(manager) = detect_manager() else {
        return Err("No supported package manager was found on this system.".to_string());
    };
    let running = running_release();

    let kernels = match manager {
        KernelManager::Pacman => Vec::new(),
        KernelManager::Apt => {
            // dpkg-query sale con código distinto de cero cuando un glob no coincide
            // con nada, lo que no es un error para nosotros: no hay núcleos de esa forma.
            let out = run_query(
                "dpkg-query",
                &[
                    "-W",
                    "-f=${Package}\\t${Status}\\n",
                    "linux-image-*",
                    "linux-modules-*",
                ],
            )?;
            let out = String::from_utf8_lossy(&out.stdout);
            parse_dpkg_kernels(&out, &running)
        }
        KernelManager::Dnf | KernelManager::Zypper => {
            // La noción propia de rpm de un paquete install-only, así que nada que
            // meramente empiece por "kernel-" puede colarse.
            let mut out = String::new();
            for capability in ["installonlypkg(kernel)", "installonlypkg(kernel-module)"] {
                let query = run_query(
                    "rpm",
                    &[
                        "-q",
                        "--whatprovides",
                        capability,
                        "--qf",
                        "%{NAME} %{VERSION}-%{RELEASE}.%{ARCH}\n",
                    ],
                )?;
                // rpm sale con código distinto de cero e imprime "no package provides ..."
                // en la salida estándar cuando nada tiene la capacidad; esa línea no debe
                // interpretarse como un núcleo.
                if query.status.success() {
                    out.push_str(&String::from_utf8_lossy(&query.stdout));
                }
            }
            // uname identifica la imagen arrancada, no necesariamente la versión RPM.
            if running.is_empty() {
                return Err("Cannot identify the running kernel".into());
            }
            let owner = run_query(
                "rpm",
                &[
                    "-qf",
                    &format!("/boot/vmlinuz-{running}"),
                    "--qf",
                    "%{VERSION}-%{RELEASE}.%{ARCH}\n",
                ],
            )?;
            let version = String::from_utf8_lossy(&owner.stdout);
            verified_rpm_kernels(&out, owner.status.success().then_some(version.trim()))?
        }
    };

    Ok(plan_removal(manager, kernels, keep))
}

/// Ante una consulta ambigua o fallida no se propone retirar ningún paquete.
fn verified_rpm_kernels(output: &str, owner: Option<&str>) -> Result<Vec<InstalledKernel>, String> {
    let kernels = parse_rpm_kernels(output, owner.unwrap_or_default());
    if !kernels.iter().any(|k| k.running) {
        return Err("Cannot identify the RPM owning the running kernel".into());
    }
    Ok(kernels)
}

/// Ejecuta la consulta del gestor de paquetes y valida su resultado para obtener el inventario
/// instalado.
fn run_query(command: &str, args: &[&str]) -> Result<std::process::Output, String> {
    let Some(path) = find_command(command) else {
        return Err(format!("The {command} executable was not found."));
    };
    Command::new(path)
        .args(args)
        .output()
        .map_err(|error| format!("Could not run {command}: {error}"))
}

/// Construye la orden privilegiada con paquetes explícitos y devuelve None si no hay objetivos
/// para no invocar un gestor con una lista vacía potencialmente peligrosa.
pub fn removal_command(plan: &KernelPlan) -> Option<Vec<String>> {
    let packages = plan.packages();
    if packages.is_empty() {
        return None;
    }
    let mut args: Vec<String> = match plan.manager {
        KernelManager::Dnf => vec!["dnf".into(), "-y".into(), "remove".into()],
        KernelManager::Apt => vec!["apt-get".into(), "-y".into(), "purge".into()],
        KernelManager::Zypper => {
            vec!["zypper".into(), "--non-interactive".into(), "remove".into()]
        }
        KernelManager::Pacman => return None,
    };
    args.extend(packages);
    Some(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Crea una versión de núcleo de prueba para comprobar las políticas de conservación.
    fn kernel(version: &str, running: bool) -> InstalledKernel {
        InstalledKernel {
            version: version.to_string(),
            packages: vec![format!("kernel-core-{version}")],
            running,
        }
    }

    /// Verifica que las versiones se ordenan por sus componentes numéricos.
    #[test]
    fn versions_compare_numerically_not_lexically() {
        assert_eq!(
            compare_versions("6.10.0", "6.9.0"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            compare_versions("6.8.0-40", "6.8.0-9"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            compare_versions("6.8.5", "6.8.5"),
            std::cmp::Ordering::Equal
        );
    }

    /// Verifica que el núcleo en ejecución nunca se propone para retirada.
    #[test]
    fn running_kernel_is_never_removed() {
        let kernels = vec![
            kernel("6.10.0", false),
            kernel("6.9.0", true), // arrancado en un núcleo más viejo
            kernel("6.8.0", false),
            kernel("6.7.0", false),
        ];
        let plan = plan_removal(KernelManager::Dnf, kernels, 1);
        let removed: Vec<_> = plan.removable.iter().map(|k| k.version.as_str()).collect();
        assert!(
            !removed.contains(&"6.9.0"),
            "running kernel must be retained"
        );
        assert!(
            !removed.contains(&"6.10.0"),
            "newest kernel must be retained"
        );
        assert_eq!(removed, vec!["6.7.0", "6.8.0"], "oldest first");
    }

    /// Verifica que se conserva la cantidad configurada de versiones de núcleo.
    #[test]
    fn keep_count_is_honoured() {
        let kernels = vec![
            kernel("6.10.0", true),
            kernel("6.9.0", false),
            kernel("6.8.0", false),
            kernel("6.7.0", false),
        ];
        let plan = plan_removal(KernelManager::Dnf, kernels, 3);
        assert_eq!(plan.retained.len(), 3);
        assert_eq!(plan.removable.len(), 1);
        assert_eq!(plan.removable[0].version, "6.7.0");
    }

    /// Verifica que no se retira el único núcleo instalado.
    #[test]
    fn a_single_installed_kernel_is_left_alone() {
        let plan = plan_removal(KernelManager::Dnf, vec![kernel("6.10.0", true)], 1);
        assert!(plan.removable.is_empty());
        assert!(plan.note.is_some());
        assert!(removal_command(&plan).is_none());
    }

    /// Verifica que el gestor de Arch no propone una limpieza de núcleos no aplicable.
    #[test]
    fn arch_reports_nothing_to_do() {
        let plan = plan_removal(KernelManager::Pacman, vec![kernel("6.10.0", true)], 1);
        assert!(plan.removable.is_empty());
        assert!(plan.note.as_deref().unwrap().contains("Arch"));
        assert!(removal_command(&plan).is_none());
    }

    /// Verifica que la salida RPM agrupa los paquetes por versión de núcleo.
    #[test]
    fn rpm_output_groups_packages_by_version() {
        let out = "\
kernel 6.9.0-1.fc40.x86_64
kernel-core 6.9.0-1.fc40.x86_64
kernel-modules 6.9.0-1.fc40.x86_64
kernel-core 6.8.0-1.fc40.x86_64
kernel-headers 6.9.0-1.fc40.x86_64
";
        let kernels = parse_rpm_kernels(out, "6.9.0-1.fc40.x86_64");
        assert_eq!(kernels.len(), 2);
        let running: Vec<_> = kernels.iter().filter(|k| k.running).collect();
        assert_eq!(running.len(), 1);
        assert_eq!(running[0].version, "6.9.0-1.fc40.x86_64");
        assert_eq!(running[0].packages.len(), 3, "headers must be excluded");
    }

    /// Verifica que los paquetes de macros de compilación no se clasifican como núcleos.
    #[test]
    fn build_macro_packages_are_not_kernels() {
        // Regresión: `kernel-srpm-macros` coincidía con el prefijo `kernel-` y se
        // ofrecía para retirada junto a los núcleos reales, con una versión
        // (1.0-28) que se ordenaba como el "núcleo más viejo" de la máquina.
        let out = "\
kernel-core 7.1.8-200.fc44.x86_64
kernel-srpm-macros 1.0-28.fc44.noarch
";
        let kernels = parse_rpm_kernels(out, "7.1.8-200.fc44.x86_64");
        assert_eq!(kernels.len(), 1);
        assert_eq!(kernels[0].version, "7.1.8-200.fc44.x86_64");
    }

    /// Verifica que los metapaquetes dpkg quedan fuera del inventario de núcleos.
    #[test]
    fn dpkg_meta_packages_are_never_listed() {
        let out = "\
linux-image-generic\tinstall ok installed
linux-image-6.8.0-40-generic\tinstall ok installed
linux-modules-6.8.0-40-generic\tinstall ok installed
linux-image-6.8.0-31-generic\tinstall ok installed
linux-image-6.8.0-20-generic\tdeinstall ok not-installed
";
        let kernels = parse_dpkg_kernels(out, "6.8.0-40-generic");
        let versions: Vec<_> = kernels.iter().map(|k| k.version.as_str()).collect();
        assert_eq!(versions, vec!["6.8.0-31-generic", "6.8.0-40-generic"]);
        assert!(
            !kernels
                .iter()
                .any(|k| k.packages.iter().any(|p| p == "linux-image-generic")),
            "the meta package pulls in future kernels and must never be removed"
        );
        assert!(
            !kernels.iter().any(|k| k.version.contains("6.8.0-20")),
            "packages already removed must be ignored"
        );
    }

    /// Verifica que las cabeceras dpkg no se convierten en núcleos ni en objetivos de retirada.
    #[test]
    fn dpkg_headers_never_become_kernels_or_removal_targets() {
        // El núcleo GA 42 de Ubuntu está en ejecución, el 41 es el de respaldo. El paquete
        // suelto `linux-headers-6.8.0-42` no debe contar como un tercer núcleo.
        let out = "\
linux-image-6.8.0-42-generic\tinstall ok installed
linux-modules-6.8.0-42-generic\tinstall ok installed
linux-modules-extra-6.8.0-42-generic\tinstall ok installed
linux-headers-6.8.0-42\tinstall ok installed
linux-headers-6.8.0-42-generic\tinstall ok installed
linux-image-6.8.0-41-generic\tinstall ok installed
linux-modules-6.8.0-41-generic\tinstall ok installed
linux-headers-6.1.0-18-common\tinstall ok installed
";
        let kernels = parse_dpkg_kernels(out, "6.8.0-42-generic");
        let versions: Vec<_> = kernels.iter().map(|k| k.version.as_str()).collect();
        assert_eq!(versions, vec!["6.8.0-41-generic", "6.8.0-42-generic"]);
        assert!(kernels
            .iter()
            .all(|k| k.packages.iter().all(|p| !p.starts_with("linux-headers-"))));
        let running = kernels.iter().find(|k| k.running).unwrap();
        assert!(running
            .packages
            .contains(&"linux-modules-extra-6.8.0-42-generic".to_string()));

        let plan = plan_removal(KernelManager::Apt, kernels, 2);
        assert!(
            plan.removable.is_empty(),
            "keep=2 must keep the fallback kernel"
        );
    }

    /// Verifica que la orden de retirada utiliza nombres explícitos y evita autoremove.
    #[test]
    fn removal_command_uses_explicit_names_never_autoremove() {
        let kernels = vec![
            kernel("6.10.0", true),
            kernel("6.9.0", false),
            kernel("6.8.0", false),
        ];
        let plan = plan_removal(KernelManager::Dnf, kernels, 1);
        let args = removal_command(&plan).expect("something to remove");
        assert!(!args.iter().any(|a| a.contains("autoremove")));
        assert_eq!(args[0], "dnf");
        assert!(args.contains(&"kernel-core-6.8.0".to_string()));
    }

    /// Verifica que apt recibe los nombres de paquete explícitos que debe purgar.
    #[test]
    fn apt_purges_by_name() {
        let kernels = vec![
            kernel("6.10.0", true),
            kernel("6.9.0", false),
            kernel("6.8.0", false),
        ];
        let plan = plan_removal(KernelManager::Apt, kernels, 1);
        let args = removal_command(&plan).expect("something to remove");
        assert_eq!(&args[..3], &["apt-get", "-y", "purge"]);
        assert!(!args.iter().any(|a| a.contains("autoremove")));
    }

    #[test]
    fn suse_running_package_is_retained_even_when_oldest() {
        let owner = "6.4.0-150600.23.7.3.x86_64";
        let input = format!(
            "kernel-default {owner}\nkernel-default 6.5.0-1.x86_64\nkernel-default 6.6.0-1.x86_64"
        );
        assert!(verified_rpm_kernels(&input, None).is_err());
        assert!(verified_rpm_kernels(&input, Some("6.4.0-150600.23.7-default")).is_err());
        let plan = plan_removal(
            KernelManager::Zypper,
            verified_rpm_kernels(&input, Some(owner)).unwrap(),
            2,
        );
        assert!(plan.removable.is_empty());
        assert!(plan
            .retained
            .iter()
            .any(|k| k.running && k.version == owner));
    }
}
