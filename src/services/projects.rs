//! Encuentra las carpetas de dependencias y compilación (node_modules, target, .venv…) de
//! proyectos en los que nadie ha trabajado durante un tiempo. Se regeneran la próxima vez
//! que se compile el proyecto, así que son peso muerto hasta entonces.
//!
//! La idea sigue el análisis de proyectos inactivos de Purge (MIT); las reglas de
//! detección de aquí están escritas para cadenas de herramientas de Linux.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use walkdir::WalkDir;

/// Profundidad máxima bajo una carpeta de búsqueda donde se buscan proyectos.
const MAX_SEARCH_DEPTH: usize = 8;
/// Profundidad máxima dentro de un proyecto donde se comprueban sus propios archivos en
/// busca de cambios recientes.
const MAX_ACTIVITY_DEPTH: usize = 6;
/// Un proyecto con más archivos que esto se trata como activo en lugar de
/// adivinarlo: mejor conservar una carpeta que borrar una en uso.
const MAX_ACTIVITY_ENTRIES: usize = 50_000;

/// Un tipo de proyecto: los archivos que marcan su raíz y las carpetas que sus
/// herramientas regeneran.
struct ProjectKind {
    markers: &'static [&'static str],
    artifacts: &'static [Artifact],
}

struct Artifact {
    name: &'static str,
    /// Un archivo que debe existir dentro, para que una carpeta hecha a mano que
    /// casualmente comparta el nombre nunca se tome por una carpeta de compilación.
    proof: Option<&'static [&'static str]>,
}

/// Prepara una búsqueda de proyectos de cualquier antigüedad para comprobar su inventario en
/// las pruebas.
const fn any(name: &'static str) -> Artifact {
    Artifact { name, proof: None }
}

/// Prepara un proyecto con evidencia de compilación para comprobar la detección de artefactos
/// en las pruebas.
const fn proven(name: &'static str, proof: &'static [&'static str]) -> Artifact {
    Artifact {
        name,
        proof: Some(proof),
    }
}

const KINDS: &[ProjectKind] = &[
    // Rust
    ProjectKind {
        markers: &["Cargo.toml"],
        artifacts: &[proven("target", &["CACHEDIR.TAG", ".rustc_info.json"])],
    },
    // JavaScript / TypeScript
    ProjectKind {
        markers: &["package.json"],
        artifacts: &[
            any("node_modules"),
            any(".next"),
            any(".nuxt"),
            any(".svelte-kit"),
            any(".parcel-cache"),
            any(".turbo"),
            any(".angular"),
        ],
    },
    // Python
    ProjectKind {
        markers: &[
            "pyproject.toml",
            "requirements.txt",
            "setup.py",
            "setup.cfg",
            "Pipfile",
        ],
        artifacts: &[
            proven(".venv", &["pyvenv.cfg"]),
            proven("venv", &["pyvenv.cfg"]),
            any(".tox"),
            any(".nox"),
            any(".mypy_cache"),
            any(".pytest_cache"),
            any(".ruff_cache"),
        ],
    },
    // Gradle (Java, Kotlin, Android)
    ProjectKind {
        markers: &[
            "build.gradle",
            "build.gradle.kts",
            "settings.gradle",
            "settings.gradle.kts",
        ],
        artifacts: &[any("build"), any(".gradle")],
    },
    // Maven
    ProjectKind {
        markers: &["pom.xml"],
        artifacts: &[proven(
            "target",
            &["classes", "maven-status", "maven-archiver"],
        )],
    },
    // Dart / Flutter
    ProjectKind {
        markers: &["pubspec.yaml"],
        artifacts: &[any(".dart_tool"), any("build")],
    },
    // Elixir
    ProjectKind {
        markers: &["mix.exs"],
        artifacts: &[any("_build"), any("deps")],
    },
    // Zig
    ProjectKind {
        markers: &["build.zig"],
        artifacts: &[any(".zig-cache"), any("zig-cache"), any("zig-out")],
    },
    // Haskell Stack
    ProjectKind {
        markers: &["stack.yaml"],
        artifacts: &[any(".stack-work")],
    },
];

/// Archivos de Git que cambian cuando alguien confirma, cambia de rama o descarga.
const GIT_ACTIVITY_FILES: &[&str] = &["HEAD", "index", "FETCH_HEAD", "ORIG_HEAD", "logs/HEAD"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InactiveProject {
    pub root: PathBuf,
    /// Carpetas regenerables encontradas en el proyecto, nunca enlaces simbólicos.
    pub artifacts: Vec<PathBuf>,
}

/// Localiza artefactos de proyectos inactivos para ofrecer espacio recuperable sin incluir
/// proyectos en uso.
pub fn find_inactive_projects(
    search_roots: &[PathBuf],
    min_age: Duration,
    now: SystemTime,
    busy_paths: &[PathBuf],
    cancelled: &AtomicBool,
) -> Vec<InactiveProject> {
    let cutoff = now.checked_sub(min_age).unwrap_or(SystemTime::UNIX_EPOCH);
    let skip: HashSet<&str> = all_artifact_names().collect();
    project_dirs(search_roots, &skip, cancelled)
        .into_iter()
        .filter(|(dir, _)| !busy_paths.iter().any(|busy| busy.starts_with(dir)))
        .filter(|(dir, _)| is_inactive_since(dir, cutoff, &skip))
        .map(|(root, artifacts)| InactiveProject { root, artifacts })
        .collect()
}

/// Un proyecto con carpetas de compilación, sea cual sea su antigüedad.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub root: PathBuf,
    /// Carpetas regenerables encontradas en el proyecto, nunca enlaces simbólicos.
    pub artifacts: Vec<PathBuf>,
    /// Algo del proyecto cambió dentro de la ventana `recent`: probablemente
    /// el usuario está trabajando en él, así que empieza fijado.
    pub recently_changed: bool,
    /// Un programa en ejecución tiene un archivo abierto o su carpeta de trabajo dentro.
    pub busy: bool,
}

/// Busca proyectos bajo las raíces configuradas para construir el inventario de artefactos
/// revisables.
pub fn find_projects(
    search_roots: &[PathBuf],
    recent: Duration,
    now: SystemTime,
    busy_paths: &[PathBuf],
    cancelled: &AtomicBool,
) -> Vec<Project> {
    let cutoff = now.checked_sub(recent).unwrap_or(SystemTime::UNIX_EPOCH);
    let skip: HashSet<&str> = all_artifact_names().collect();
    let mut found = Vec::new();
    for (dir, artifacts) in project_dirs(search_roots, &skip, cancelled) {
        let busy = busy_paths.iter().any(|path| path.starts_with(&dir));
        let recently_changed = !is_inactive_since(&dir, cutoff, &skip);
        found.push(Project {
            root: dir,
            artifacts,
            recently_changed,
            busy,
        });
    }
    found
}

/// Identifica directorios de proyectos para limitar el análisis a ubicaciones reconocibles.
fn project_dirs(
    search_roots: &[PathBuf],
    skip: &HashSet<&str>,
    cancelled: &AtomicBool,
) -> Vec<(PathBuf, Vec<PathBuf>)> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for search_root in search_roots {
        let walker = WalkDir::new(search_root)
            .follow_links(false)
            .max_depth(MAX_SEARCH_DEPTH)
            .into_iter()
            .filter_entry(|entry| {
                entry.depth() == 0
                    || (entry.file_type().is_dir() && !is_hidden(entry.path()) && {
                        let name = entry.file_name().to_string_lossy();
                        !skip.contains(name.as_ref())
                    })
            });
        for entry in walker.flatten() {
            if cancelled.load(Ordering::Relaxed) {
                return found;
            }
            if !entry.file_type().is_dir() || !seen.insert(entry.path().to_path_buf()) {
                continue;
            }
            let artifacts = project_artifacts(entry.path());
            if !artifacts.is_empty() {
                found.push((entry.path().to_path_buf(), artifacts));
            }
        }
    }
    found
}

/// Reúne los nombres de artefactos admitidos para mantener consistente la detección entre
/// tecnologías.
fn all_artifact_names() -> impl Iterator<Item = &'static str> {
    KINDS
        .iter()
        .flat_map(|kind| kind.artifacts.iter().map(|artifact| artifact.name))
}

/// Detecta entradas ocultas para aplicar la política de recorrido de proyectos.
fn is_hidden(path: &Path) -> bool {
    path.file_name()
        .map(|name| name.to_string_lossy().starts_with('.'))
        .unwrap_or(false)
}

/// Reconoce las carpetas generadas de un proyecto para separarlas de sus fuentes.
fn project_artifacts(dir: &Path) -> Vec<PathBuf> {
    let mut artifacts = Vec::new();
    for kind in KINDS {
        if !kind.markers.iter().any(|marker| dir.join(marker).is_file()) {
            continue;
        }
        for artifact in kind.artifacts {
            let path = dir.join(artifact.name);
            // symlink_metadata: un enlace a una carpeta en otra parte no es nuestro.
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.file_type().is_dir() || artifacts.contains(&path) {
                continue;
            }
            let proven = artifact
                .proof
                .is_none_or(|proof| proof.iter().any(|p| path.join(p).exists()));
            if proven {
                artifacts.push(path);
            }
        }
    }
    artifacts
}

/// Evalúa si el proyecto carece de actividad desde el límite indicado para decidir su
/// clasificación.
fn is_inactive_since(project: &Path, cutoff: SystemTime, skip: &HashSet<&str>) -> bool {
    let recent = |path: &Path| {
        fs::symlink_metadata(path)
            .and_then(|meta| meta.modified())
            .map(|modified| modified > cutoff)
            .unwrap_or(false)
    };

    let git = project.join(".git");
    if GIT_ACTIVITY_FILES
        .iter()
        .any(|file| recent(&git.join(file)))
    {
        return false;
    }

    let walker = WalkDir::new(project)
        .follow_links(false)
        .max_depth(MAX_ACTIVITY_DEPTH)
        .into_iter()
        .filter_entry(|entry| {
            entry.depth() == 0 || {
                let name = entry.file_name().to_string_lossy();
                !name.starts_with('.') && !skip.contains(name.as_ref())
            }
        });
    for (count, entry) in walker.enumerate() {
        if count >= MAX_ACTIVITY_ENTRIES {
            return false;
        }
        let Ok(entry) = entry else { continue };
        let modified = entry.metadata().ok().and_then(|meta| meta.modified().ok());
        if modified.is_some_and(|modified| modified > cutoff) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    use tempfile::TempDir;

    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    /// Examina las fechas del árbol para valorar la actividad sin confundir los artefactos con
    /// cambios de fuentes.
    fn age_tree(path: &Path, when: SystemTime) {
        for entry in WalkDir::new(path)
            .contents_first(true)
            .into_iter()
            .flatten()
        {
            if entry.path_is_symlink() {
                continue;
            }
            let file = if entry.file_type().is_dir() {
                File::open(entry.path())
            } else {
                File::options().write(true).open(entry.path())
            };
            file.unwrap().set_modified(when).unwrap();
        }
    }

    /// Comprueba las señales de un proyecto Node para identificar sus dependencias
    /// regenerables.
    fn node_project(parent: &Path, name: &str) -> PathBuf {
        let root = parent.join(name);
        fs::create_dir_all(root.join("node_modules/left-pad")).unwrap();
        fs::write(root.join("package.json"), "{}").unwrap();
        fs::write(root.join("index.js"), "").unwrap();
        fs::write(root.join("node_modules/left-pad/index.js"), "").unwrap();
        root
    }

    /// Prepara una búsqueda de prueba para comprobar la detección de proyectos temporales.
    fn find(roots: &[PathBuf], busy: &[PathBuf]) -> Vec<InactiveProject> {
        find_inactive_projects(
            roots,
            90 * DAY,
            SystemTime::now(),
            busy,
            &AtomicBool::new(false),
        )
    }

    /// Verifica que los proyectos antiguos se detectan y los recientes se conservan.
    #[test]
    fn finds_old_projects_and_leaves_recent_ones() {
        let dir = TempDir::new().unwrap();
        let old = node_project(dir.path(), "old");
        let recent = node_project(dir.path(), "recent");
        age_tree(&old, SystemTime::now() - 200 * DAY);
        age_tree(&recent, SystemTime::now() - 200 * DAY);
        fs::write(recent.join("index.js"), "changed").unwrap();

        let found = find(&[dir.path().to_path_buf()], &[]);
        assert_eq!(
            found,
            vec![InactiveProject {
                root: old.clone(),
                artifacts: vec![old.join("node_modules")],
            }]
        );
    }

    /// Verifica que una compilación reciente no equivale a cambios recientes en las fuentes.
    #[test]
    fn a_recent_build_does_not_make_a_project_active() {
        let dir = TempDir::new().unwrap();
        let project = node_project(dir.path(), "app");
        age_tree(&project, SystemTime::now() - 200 * DAY);
        fs::write(project.join("node_modules/left-pad/index.js"), "new").unwrap();

        assert_eq!(find(&[dir.path().to_path_buf()], &[]).len(), 1);
    }

    /// Verifica que una confirmación Git reciente mantiene el proyecto fuera de los inactivos.
    #[test]
    fn a_recent_git_commit_keeps_the_project() {
        let dir = TempDir::new().unwrap();
        let project = node_project(dir.path(), "app");
        fs::create_dir_all(project.join(".git")).unwrap();
        fs::write(project.join(".git/HEAD"), "ref: refs/heads/main").unwrap();
        age_tree(&project, SystemTime::now() - 200 * DAY);
        File::options()
            .write(true)
            .open(project.join(".git/HEAD"))
            .unwrap()
            .set_modified(SystemTime::now() - DAY)
            .unwrap();

        assert!(find(&[dir.path().to_path_buf()], &[]).is_empty());
    }

    /// Verifica que se excluyen proyectos utilizados por procesos activos.
    #[test]
    fn skips_projects_a_program_is_working_in() {
        let dir = TempDir::new().unwrap();
        let project = node_project(dir.path(), "app");
        age_tree(&project, SystemTime::now() - 200 * DAY);

        let busy = vec![project.join("node_modules/left-pad/index.js")];
        assert!(find(&[dir.path().to_path_buf()], &busy).is_empty());
    }

    /// Verifica que una carpeta target necesita evidencia de compilación antes de ofrecerse
    /// como artefacto.
    #[test]
    fn needs_proof_before_taking_a_target_folder() {
        let dir = TempDir::new().unwrap();
        let project = dir.path().join("crate");
        fs::create_dir_all(project.join("target/debug")).unwrap();
        fs::write(project.join("Cargo.toml"), "").unwrap();
        age_tree(&project, SystemTime::now() - 200 * DAY);
        assert!(find(&[dir.path().to_path_buf()], &[]).is_empty());

        fs::write(project.join("target/CACHEDIR.TAG"), "").unwrap();
        age_tree(&project, SystemTime::now() - 200 * DAY);
        let found = find(&[dir.path().to_path_buf()], &[]);
        assert_eq!(found[0].artifacts, vec![project.join("target")]);
    }

    /// Verifica que el inventario incluye proyectos de todas las edades y distingue los
    /// recientes.
    #[test]
    fn lists_projects_of_any_age_and_marks_recent_ones() {
        let dir = TempDir::new().unwrap();
        let old = node_project(dir.path(), "old");
        let recent = node_project(dir.path(), "recent");
        age_tree(&old, SystemTime::now() - 200 * DAY);
        let mut found = find_projects(
            &[dir.path().to_path_buf()],
            7 * DAY,
            SystemTime::now(),
            &[],
            &AtomicBool::new(false),
        );
        found.sort_by(|a, b| a.root.cmp(&b.root));
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].root, old);
        assert!(!found[0].recently_changed);
        assert_eq!(found[1].root, recent);
        assert!(found[1].recently_changed);
    }

    /// Verifica que el recorrido no sigue enlaces a carpetas de compilación.
    #[test]
    fn never_follows_a_symlinked_build_folder() {
        let dir = TempDir::new().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        let project = dir.path().join("app");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("package.json"), "{}").unwrap();
        std::os::unix::fs::symlink(&elsewhere, project.join("node_modules")).unwrap();
        age_tree(dir.path(), SystemTime::now() - 200 * DAY);

        assert!(find(&[dir.path().to_path_buf()], &[]).is_empty());
    }
}
