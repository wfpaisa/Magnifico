//! Datos grandes y que se pueden volver a descargar que ninguna regla de limpieza cubre: juegos
//! instalados y modelos de IA. Cada búsqueda devuelve rutas etiquetadas; el escáner las mide.
//!
//! Ubicaciones (valores por defecto de Linux, nativo y Flatpak):
//! - Steam: `~/.local/share/Steam` (también `~/.steam/steam`, Flatpak
//!   `~/.var/app/com.valvesoftware.Steam/.local/share/Steam`). Las bibliotecas
//!   extra se listan en `steamapps/libraryfolders.vdf`; cada juego es un
//!   `appmanifest_<id>.acf` con su `installdir` bajo `steamapps/common`.
//!   `compatdata` contiene prefijos de Proton con partidas guardadas y nunca se lista.
//! - Heroic: `~/.config/heroic` (Flatpak `~/.var/app/com.heroicgameslauncher.hgl/config/heroic`).
//!   Juegos de Epic vía Legendary en `legendaryConfig/legendary/installed.json`,
//!   GOG en `gog_store/installed.json`, Amazon en `nile_config/nile/installed.json`.
//! - Hugging Face: `$HF_HUB_CACHE`, `$HF_HOME/hub` o `~/.cache/huggingface/hub`,
//!   una carpeta `models--org--name` o `datasets--org--name` por descarga.
//! - Ollama: `$OLLAMA_MODELS` o `~/.ollama/models` (blobs compartidos entre
//!   modelos, así que se ofrece como un único elemento).
//! - LM Studio: `~/.lmstudio/models/<publisher>/<model>` (antes
//!   `~/.cache/lm-studio/models`).
//! - vLLM: `~/.cache/vllm` (cache de compilación, se reconstruye al siguiente arranque).
//! - PyTorch Hub: `~/.cache/torch/hub`.
//! - Juegos sueltos: cada carpeta de `~/Games` que ningún lanzador anterior liste.
//!
//! Las raíces se resuelven primero a través de enlaces simbólicos
//! (`~/.cache/huggingface` o `~/Games` suelen apuntar a otro disco): las
//! comprobaciones de borrado rechazan cualquier ruta que pase por un enlace
//! simbólico, así que lo que se lista es la ruta real.

use std::fs;
use std::path::{Path, PathBuf};

/// Un elemento que el usuario puede elegir, formado por una o más rutas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BigItem {
    pub label: String,
    pub paths: Vec<PathBuf>,
}

impl BigItem {
    /// Inicializa el estado y las dependencias de este componente para gestionar los juegos y
    /// modelos instalados.
    fn new(label: impl Into<String>, paths: Vec<PathBuf>) -> Self {
        Self {
            label: label.into(),
            paths,
        }
    }
}

/// Lo que un lanzador de juegos tiene instalado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launcher {
    Steam,
    Heroic,
    /// Una carpeta de `~/Games` que ningún lanzador reclama.
    Folder,
}

/// Busca instalaciones de juegos conocidas para ofrecerlas en el inventario de elementos
/// grandes.
pub fn find_games(home: &Path) -> Vec<(Launcher, BigItem)> {
    let mut games: Vec<(Launcher, BigItem)> = steam_games(home)
        .into_iter()
        .map(|item| (Launcher::Steam, item))
        .collect();
    games.extend(
        heroic_games(home)
            .into_iter()
            .map(|item| (Launcher::Heroic, item)),
    );
    let listed: Vec<PathBuf> = games
        .iter()
        .flat_map(|(_, item)| item.paths.clone())
        .collect();
    games.extend(
        loose_games(home, &listed)
            .into_iter()
            .map(|item| (Launcher::Folder, item)),
    );
    games
}

/// Localiza juegos fuera de los lanzadores conocidos para ampliar el inventario sin duplicar
/// instalaciones.
fn loose_games(home: &Path, listed: &[PathBuf]) -> Vec<BigItem> {
    read_dirs(&real(&home.join("Games")))
        .into_iter()
        .filter(|dir| {
            !listed
                .iter()
                .any(|path| path.starts_with(dir) || dir.starts_with(path))
        })
        .map(|dir| BigItem::new(file_name(&dir), vec![dir]))
        .collect()
}

/// Resuelve la ubicación real de una raíz para medir el disco al que pertenece.
fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Localiza modelos de IA descargados para presentar sus nombres y el espacio que ocupan.
pub fn find_ai_models(home: &Path) -> Vec<BigItem> {
    let mut items = Vec::new();

    let hf_hub = std::env::var_os("HF_HUB_CACHE")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HF_HOME").map(|h| PathBuf::from(h).join("hub")))
        .unwrap_or_else(|| home.join(".cache/huggingface/hub"));
    for entry in read_dirs(&real(&hf_hub)) {
        let name = file_name(&entry);
        let label = name
            .strip_prefix("models--")
            .or_else(|| name.strip_prefix("datasets--"))
            .map(|rest| format!("Hugging Face · {}", rest.replace("--", "/")));
        if let Some(label) = label {
            items.push(BigItem::new(label, vec![entry]));
        }
    }

    let ollama = std::env::var_os("OLLAMA_MODELS")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".ollama/models"));
    let ollama = real(&ollama);
    if ollama.is_dir() {
        items.push(BigItem::new("Ollama", vec![ollama]));
    }

    for root in [
        home.join(".lmstudio/models"),
        home.join(".cache/lm-studio/models"),
    ] {
        for publisher in read_dirs(&real(&root)) {
            for model in read_dirs(&publisher) {
                let label = format!("LM Studio · {}", file_name(&model));
                items.push(BigItem::new(label, vec![model]));
            }
        }
    }

    for (label, path) in [
        ("vLLM", home.join(".cache/vllm")),
        ("PyTorch Hub", home.join(".cache/torch/hub")),
        ("Whisper", home.join(".cache/whisper")),
    ] {
        let path = real(&path);
        if path.is_dir() {
            items.push(BigItem::new(label, vec![path]));
        }
    }
    items
}

/// Reúne las ubicaciones conocidas de Steam para descubrir sus bibliotecas.
fn steam_roots(home: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    for candidate in [
        home.join(".local/share/Steam"),
        home.join(".steam/steam"),
        home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam"),
    ] {
        let Ok(real) = fs::canonicalize(&candidate) else {
            continue;
        };
        if real.join("steamapps").is_dir() && !roots.contains(&real) {
            roots.push(real);
        }
    }
    roots
}

/// Lee las bibliotecas configuradas de Steam para buscar juegos en todos sus discos.
fn steam_libraries(home: &Path) -> Vec<PathBuf> {
    let mut libraries = Vec::new();
    for root in steam_roots(home) {
        if !libraries.contains(&root) {
            libraries.push(root.clone());
        }
        let vdf = fs::read_to_string(root.join("steamapps/libraryfolders.vdf")).unwrap_or_default();
        for (key, value) in vdf_pairs(&vdf) {
            if key == "path" {
                let path = fs::canonicalize(&value).unwrap_or_else(|_| PathBuf::from(&value));
                if path.join("steamapps").is_dir() && !libraries.contains(&path) {
                    libraries.push(path);
                }
            }
        }
    }
    libraries
}

/// Interpreta los manifiestos de Steam para incluir únicamente instalaciones existentes.
fn steam_games(home: &Path) -> Vec<BigItem> {
    let mut items = Vec::new();
    for library in steam_libraries(home) {
        let steamapps = library.join("steamapps");
        let Ok(entries) = fs::read_dir(&steamapps) else {
            continue;
        };
        for entry in entries.flatten() {
            let manifest = entry.path();
            let name = file_name(&manifest);
            if !(name.starts_with("appmanifest_") && name.ends_with(".acf")) {
                continue;
            }
            let text = fs::read_to_string(&manifest).unwrap_or_default();
            let pairs = vdf_pairs(&text);
            let get = |key: &str| {
                pairs
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                    .map(|(_, v)| v.clone())
            };
            let Some(installdir) = get("installdir").filter(|d| safe_component(d)) else {
                continue;
            };
            let folder = steamapps.join("common").join(&installdir);
            if !folder.is_dir() {
                continue;
            }
            let title = get("name").unwrap_or(installdir);
            // Quitar también el manifiesto hace que Steam muestre el juego como no
            // instalado en lugar de roto.
            items.push(BigItem::new(title, vec![folder, manifest]));
        }
        let shaders = steamapps.join("shadercache");
        if shaders.is_dir() {
            items.push(BigItem::new("Steam · shader cache", vec![shaders]));
        }
    }
    items
}

/// Lee las instalaciones de Heroic para incorporar sus juegos al inventario.
fn heroic_games(home: &Path) -> Vec<BigItem> {
    let mut items = Vec::new();
    for config in [
        home.join(".config/heroic"),
        home.join(".var/app/com.heroicgameslauncher.hgl/config/heroic"),
    ] {
        // Legendary (Epic) y Nile (Amazon): { "id": { "title", "install_path" } }
        for file in [
            config.join("legendaryConfig/legendary/installed.json"),
            config.join("nile_config/nile/installed.json"),
        ] {
            let Some(json) = read_json(&file) else {
                continue;
            };
            let games: Vec<&serde_json::Value> = match &json {
                serde_json::Value::Object(map) => map.values().collect(),
                serde_json::Value::Array(list) => list.iter().collect(),
                _ => Vec::new(),
            };
            for game in games {
                push_install(&mut items, game, &["title", "app_name", "id"]);
            }
        }
        // GOG: { "installed": [ { "appName", "install_path" } ] }
        if let Some(json) = read_json(&config.join("gog_store/installed.json")) {
            if let Some(list) = json.get("installed").and_then(|v| v.as_array()) {
                for game in list {
                    push_install(&mut items, game, &["title"]);
                }
            }
        }
    }
    items
}

/// Añade una instalación válida evitando duplicados para mantener fiel el recuento de juegos.
fn push_install(items: &mut Vec<BigItem>, game: &serde_json::Value, title_keys: &[&str]) {
    let Some(path) = game.get("install_path").and_then(|v| v.as_str()) else {
        return;
    };
    let path = real(Path::new(path));
    if !path.is_dir() || items.iter().any(|item| item.paths.contains(&path)) {
        return;
    }
    let title = title_keys
        .iter()
        .find_map(|key| game.get(*key).and_then(|v| v.as_str()))
        .map(str::to_owned)
        .unwrap_or_else(|| file_name(&path));
    items.push(BigItem::new(title, vec![path]));
}

/// Lee un archivo JSON de inventario para interpretar metadatos de lanzadores y modelos.
fn read_json(path: &Path) -> Option<serde_json::Value> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

/// Extrae pares clave y valor de VDF para leer los archivos de configuración de Steam.
fn vdf_pairs(text: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for line in text.lines() {
        let quoted: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
        if let [key, value] = quoted.as_slice() {
            pairs.push(((*key).to_owned(), value.replace("\\\\", "\\")));
        }
    }
    pairs
}

/// Valida un componente de ruta para impedir que los metadatos desvíen la búsqueda fuera de su
/// ubicación.
fn safe_component(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains('/')
}

/// Enumera subdirectorios de una ubicación para descubrir instalaciones y modelos.
fn read_dirs(path: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs
}

/// Extrae el nombre de una ruta para identificar el elemento sin mostrar su ubicación completa.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Verifica que los manifiestos Steam solo aportan instalaciones cuyas carpetas existen.
    #[test]
    fn reads_steam_manifests_and_skips_missing_folders() {
        let home = TempDir::new().unwrap();
        let apps = home.path().join(".local/share/Steam/steamapps");
        fs::create_dir_all(apps.join("common/Portal")).unwrap();
        fs::write(
            apps.join("appmanifest_400.acf"),
            "\"AppState\"\n{\n\t\"appid\"\t\t\"400\"\n\t\"name\"\t\t\"Portal\"\n\t\"installdir\"\t\t\"Portal\"\n}\n",
        )
        .unwrap();
        fs::write(
            apps.join("appmanifest_500.acf"),
            "\"name\" \"Gone\"\n\"installdir\" \"Gone\"\n",
        )
        .unwrap();
        fs::write(
            apps.join("appmanifest_600.acf"),
            "\"name\" \"Evil\"\n\"installdir\" \"..\"\n",
        )
        .unwrap();

        let games = steam_games(home.path());
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].label, "Portal");
        assert!(games[0].paths[0].ends_with("steamapps/common/Portal"));
        assert!(games[0].paths[1].ends_with("appmanifest_400.acf"));
    }

    /// Verifica que los modelos de Hugging Face se presentan con nombres reconocibles.
    #[test]
    fn lists_hugging_face_downloads_by_name() {
        let home = TempDir::new().unwrap();
        let hub = home.path().join(".cache/huggingface/hub");
        fs::create_dir_all(hub.join("models--Qwen--Qwen3-8B")).unwrap();
        fs::create_dir_all(hub.join(".locks")).unwrap();
        std::env::remove_var("HF_HUB_CACHE");
        std::env::remove_var("HF_HOME");
        let labels: Vec<String> = find_ai_models(home.path())
            .into_iter()
            .map(|item| item.label)
            .collect();
        assert_eq!(labels, vec!["Hugging Face · Qwen/Qwen3-8B".to_string()]);
    }

    /// Verifica que las raíces enlazadas se asocian con su ubicación real y su disco.
    #[test]
    fn follows_symlinked_roots_to_the_real_disk() {
        let home = TempDir::new().unwrap();
        let disk = TempDir::new().unwrap();
        fs::create_dir_all(disk.path().join("hf/hub/models--gpt2")).unwrap();
        fs::create_dir_all(disk.path().join("games/Portal")).unwrap();
        fs::create_dir_all(home.path().join(".cache")).unwrap();
        std::os::unix::fs::symlink(
            disk.path().join("hf"),
            home.path().join(".cache/huggingface"),
        )
        .unwrap();
        std::os::unix::fs::symlink(disk.path().join("games"), home.path().join("Games")).unwrap();
        std::env::remove_var("HF_HUB_CACHE");
        std::env::remove_var("HF_HOME");
        let real_disk = fs::canonicalize(disk.path()).unwrap();

        let models = find_ai_models(home.path());
        assert_eq!(models[0].paths, vec![real_disk.join("hf/hub/models--gpt2")]);

        let games = loose_games(home.path(), &[]);
        assert_eq!(games[0].label, "Portal");
        assert_eq!(games[0].paths, vec![real_disk.join("games/Portal")]);
    }

    /// Verifica que los juegos independientes no duplican instalaciones de lanzadores.
    #[test]
    fn loose_games_skip_launcher_installs() {
        let home = TempDir::new().unwrap();
        let games = home.path().join("Games");
        fs::create_dir_all(games.join("Heroic/Hades")).unwrap();
        fs::create_dir_all(games.join("Mine")).unwrap();
        let real_games = fs::canonicalize(&games).unwrap();
        let found = loose_games(home.path(), &[real_games.join("Heroic/Hades")]);
        let labels: Vec<String> = found.into_iter().map(|item| item.label).collect();
        assert_eq!(labels, vec!["Mine".to_string()]);
    }
}
