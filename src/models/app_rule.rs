use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppRule {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    /// Ruta a limpiar (puede contener ~ para la carpeta personal)
    pub path: PathBuf,
    pub enabled: bool,
    pub builtin: bool,
}

/// Prefijos de ruta de las reglas incorporadas que pertenecen a herramientas de programación.
const DEVELOPER_TOOL_PATHS: &[&str] = &[
    "~/.npm/",
    "~/.cache/yarn",
    "~/.cache/pnpm",
    "~/.local/share/pnpm/store",
    "~/.cache/pip",
    "~/.cache/pypoetry",
    "~/.cache/uv",
    "~/.cargo/",
    "~/.m2/",
    "~/.gradle/",
    "~/go/pkg/mod/cache",
    "~/.cache/go-build",
    "~/.bun/",
    "~/.cache/pre-commit",
    "~/.pub-cache/",
    "~/.cache/node-gyp",
    "~/.cache/deno",
    "~/.cache/composer",
    "~/.config/Code/",
    "~/.cache/JetBrains",
    "~/.var/app/com.visualstudio.code/",
];

impl AppRule {
    /// Inicializa el estado y las dependencias de este componente para gestionar las reglas de
    /// aplicaciones.
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        path: impl Into<PathBuf>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: description.into(),
            path: path.into(),
            enabled: false,
            builtin: false,
        }
    }

    /// Construye una regla incorporada con su identidad estable para reconocerla al cargar o
    /// actualizar la configuración.
    pub fn builtin(
        name: impl Into<String>,
        description: impl Into<String>,
        path: impl Into<PathBuf>,
    ) -> Self {
        let mut rule = Self::new(name, description, path);
        rule.builtin = true;
        rule
    }

    /// Expande la ruta configurada para localizar los datos reales del usuario.
    pub fn expanded_path(&self) -> Option<PathBuf> {
        let path_str = self.path.to_string_lossy();
        if path_str.starts_with("~/") {
            dirs::home_dir().map(|home| home.join(&path_str[2..]))
        } else if path_str == "~" {
            dirs::home_dir()
        } else {
            Some(self.path.clone())
        }
    }

    /// Distingue las cachés de herramientas de desarrollo para aplicar su clasificación y
    /// política de revisión.
    pub fn is_developer_tool(&self) -> bool {
        let path = self.path.to_string_lossy();
        DEVELOPER_TOOL_PATHS
            .iter()
            .any(|prefix| path.starts_with(prefix))
    }

    /// Construye las reglas iniciales para ofrecer objetivos de limpieza conocidos.
    pub fn defaults() -> Vec<Self> {
        vec![
            Self::builtin(
                "NPM Cache",
                "Node.js package manager cache",
                "~/.npm/_cacache",
            ),
            Self::builtin("NPM Logs", "Node.js package manager logs", "~/.npm/_logs"),
            Self::builtin("Yarn Cache", "Yarn package manager cache", "~/.cache/yarn"),
            Self::builtin(
                "Yarn Logs",
                "Yarn package manager logs",
                "~/.cache/yarn/logs",
            ),
            Self::builtin("pnpm Cache", "pnpm package manager cache", "~/.cache/pnpm"),
            Self::builtin("pip Cache", "Python package manager cache", "~/.cache/pip"),
            Self::builtin("Poetry Cache", "Python Poetry cache", "~/.cache/pypoetry"),
            Self::builtin(
                "Cargo Cache",
                "Rust package manager cache (registry only)",
                "~/.cargo/registry/cache",
            ),
            Self::builtin(
                "Maven Cache",
                "Java Maven repository cache",
                "~/.m2/repository",
            ),
            Self::builtin(
                "Gradle Cache",
                "Java Gradle build cache",
                "~/.gradle/caches",
            ),
            Self::builtin("Go Mod Cache", "Go module cache", "~/go/pkg/mod/cache"),
            Self::builtin(
                "Go Build Cache",
                "Go compiler build cache",
                "~/.cache/go-build",
            ),
            Self::builtin(
                "Bun Cache",
                "Bun package manager cache",
                "~/.bun/install/cache",
            ),
            Self::builtin(
                "pre-commit Cache",
                "pre-commit hook environment cache",
                "~/.cache/pre-commit",
            ),
            Self::builtin(
                "VS Code Cache",
                "Visual Studio Code cache",
                "~/.config/Code/Cache",
            ),
            Self::builtin(
                "VS Code CachedData",
                "Visual Studio Code cached data",
                "~/.config/Code/CachedData",
            ),
            Self::builtin(
                "JetBrains Cache",
                "JetBrains IDE caches",
                "~/.cache/JetBrains",
            ),
            Self::builtin(
                "Cargo Git Cache",
                "Rust git dependencies checked out by cargo",
                "~/.cargo/git/db",
            ),
            Self::builtin(
                "pnpm Store",
                "pnpm content-addressable package store",
                "~/.local/share/pnpm/store",
            ),
            Self::builtin("uv Cache", "Python uv package cache", "~/.cache/uv"),
            Self::builtin(
                "Gradle Wrapper Downloads",
                "Gradle versions downloaded by project wrappers",
                "~/.gradle/wrapper/dists",
            ),
            Self::builtin(
                "Dart/Flutter Pub Cache",
                "Packages downloaded by dart pub and flutter",
                "~/.pub-cache/hosted",
            ),
            Self::builtin(
                "node-gyp Cache",
                "Node.js native build headers",
                "~/.cache/node-gyp",
            ),
            Self::builtin("Deno Cache", "Deno module cache", "~/.cache/deno"),
            Self::builtin(
                "Composer Cache",
                "PHP Composer package cache",
                "~/.cache/composer",
            ),
            Self::builtin(
                "Spotify Cache",
                "Spotify streaming cache",
                "~/.cache/spotify",
            ),
            Self::builtin(
                "Discord Cache",
                "Discord application cache",
                "~/.config/discord/Cache",
            ),
            Self::builtin(
                "Discord Code Cache",
                "Discord JavaScript bundle cache",
                "~/.config/discord/Code Cache",
            ),
            Self::builtin(
                "Discord GPU Cache",
                "Discord GPU shader cache",
                "~/.config/discord/GPUCache",
            ),
            Self::builtin(
                "Slack Cache",
                "Slack application cache",
                "~/.config/Slack/Cache",
            ),
            Self::builtin(
                "Slack Code Cache",
                "Slack JavaScript bundle cache",
                "~/.config/Slack/Code Cache",
            ),
            Self::builtin(
                "Slack GPU Cache",
                "Slack GPU shader cache",
                "~/.config/Slack/GPUCache",
            ),
            Self::builtin(
                "Teams Cache",
                "Microsoft Teams cache",
                "~/.config/Microsoft/Microsoft Teams/Cache",
            ),
            Self::builtin(
                "Teams Code Cache",
                "Microsoft Teams JavaScript bundle cache",
                "~/.config/Microsoft/Microsoft Teams/Code Cache",
            ),
            Self::builtin(
                "Teams GPU Cache",
                "Microsoft Teams GPU shader cache",
                "~/.config/Microsoft/Microsoft Teams/GPUCache",
            ),
            Self::builtin(
                "Flatpak VS Code Cache",
                "Visual Studio Code Flatpak cache",
                "~/.var/app/com.visualstudio.code/cache",
            ),
            Self::builtin(
                "Flatpak Discord Cache",
                "Discord Flatpak cache",
                "~/.var/app/com.discordapp.Discord/cache",
            ),
            Self::builtin(
                "Flatpak Slack Cache",
                "Slack Flatpak cache",
                "~/.var/app/com.slack.Slack/cache",
            ),
            Self::builtin(
                "Flatpak Spotify Cache",
                "Spotify Flatpak cache",
                "~/.var/app/com.spotify.Client/cache",
            ),
            Self::builtin(
                "Flatpak Firefox Cache",
                "Firefox Flatpak cache",
                "~/.var/app/org.mozilla.firefox/cache",
            ),
            Self::builtin(
                "Flatpak Chromium Cache",
                "Chromium Flatpak cache",
                "~/.var/app/org.chromium.Chromium/cache",
            ),
            Self::builtin(
                "User State Logs",
                "Top-level XDG state log files",
                "~/.local/state/*.log",
            ),
            Self::builtin(
                "Application State Logs",
                "Per-application XDG state log files",
                "~/.local/state/*/*.log",
            ),
            Self::builtin(
                "User Journal Logs",
                "Systemd user journal logs",
                "~/.local/share/systemd/journal",
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifica que las cachés de desarrollo se distinguen de las cachés generales de
    /// aplicaciones.
    #[test]
    fn developer_tools_are_told_apart_from_app_caches() {
        let rules = AppRule::defaults();
        let find = |name: &str| rules.iter().find(|r| r.name == name).unwrap();
        assert!(find("Cargo Cache").is_developer_tool());
        assert!(find("NPM Logs").is_developer_tool());
        assert!(find("JetBrains Cache").is_developer_tool());
        assert!(!find("Spotify Cache").is_developer_tool());
        assert!(!find("Discord Cache").is_developer_tool());
    }
}
