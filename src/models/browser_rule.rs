use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BrowserType {
    Firefox,
    Chrome,
    Chromium,
    Brave,
    Edge,
    Opera,
    Vivaldi,
    Yandex,
    DuckDuckGo,
}

impl BrowserType {
    /// Proporciona el nombre legible del elemento para mostrarlo en la interfaz.
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Firefox => "Firefox",
            Self::Chrome => "Google Chrome",
            Self::Chromium => "Chromium",
            Self::Brave => "Brave",
            Self::Edge => "Microsoft Edge",
            Self::Opera => "Opera",
            Self::Vivaldi => "Vivaldi",
            Self::Yandex => "Yandex Browser",
            Self::DuckDuckGo => "DuckDuckGo",
        }
    }

    /// Devuelve el recurso integrado del navegador para mostrar su identidad sin depender del
    /// tema del escritorio.
    pub fn icon_resource(&self) -> &'static str {
        match self {
            Self::Firefox => "/io/github/wfpaisa/Magnifico/icons/browsers/firefox.svg",
            Self::Chrome => "/io/github/wfpaisa/Magnifico/icons/browsers/chrome.svg",
            Self::Chromium => "/io/github/wfpaisa/Magnifico/icons/browsers/chromium.svg",
            Self::Brave => "/io/github/wfpaisa/Magnifico/icons/browsers/brave.svg",
            Self::Edge => "/io/github/wfpaisa/Magnifico/icons/browsers/edge.svg",
            Self::Opera => "/io/github/wfpaisa/Magnifico/icons/browsers/opera.svg",
            Self::Vivaldi => "/io/github/wfpaisa/Magnifico/icons/browsers/vivaldi.svg",
            Self::Yandex => "/io/github/wfpaisa/Magnifico/icons/browsers/yandex.svg",
            Self::DuckDuckGo => "/io/github/wfpaisa/Magnifico/icons/browsers/duckduckgo.svg",
        }
    }

    /// Selecciona el nombre del icono que representa este elemento en la interfaz.
    pub fn icon_name(&self) -> &'static str {
        match self {
            Self::Firefox => "firefox",
            Self::Chrome => "google-chrome",
            Self::Chromium => "chromium",
            Self::Brave => "brave",
            Self::Edge => "microsoft-edge",
            Self::Opera => "opera",
            Self::Vivaldi => "vivaldi",
            Self::Yandex => "yandex-browser",
            Self::DuckDuckGo => "web-browser",
        }
    }

    /// Reúne los ejecutables conocidos del navegador para detectar su instalación y sus
    /// procesos.
    fn executable_names(&self) -> &'static [&'static str] {
        match self {
            Self::Firefox => &["firefox", "firefox-esr"],
            Self::Chrome => &["google-chrome", "google-chrome-stable"],
            Self::Chromium => &["chromium", "chromium-browser"],
            Self::Brave => &["brave-browser", "brave-browser-stable"],
            Self::Edge => &["microsoft-edge", "microsoft-edge-stable"],
            Self::Opera => &["opera"],
            Self::Vivaldi => &["vivaldi", "vivaldi-stable"],
            Self::Yandex => &["yandex-browser", "yandex-browser-stable"],
            Self::DuckDuckGo => &["duckduckgo"],
        }
    }

    /// Reúne los lanzadores conocidos para reconocer instalaciones del navegador.
    fn desktop_file_names(&self) -> &'static [&'static str] {
        match self {
            Self::Firefox => &[
                "firefox.desktop",
                "firefox_firefox.desktop",
                "org.mozilla.firefox.desktop",
            ],
            Self::Chrome => &[
                "google-chrome.desktop",
                "google-chrome-stable.desktop",
                "com.google.Chrome.desktop",
            ],
            Self::Chromium => &[
                "chromium.desktop",
                "chromium-browser.desktop",
                "chromium_chromium.desktop",
                "org.chromium.Chromium.desktop",
            ],
            Self::Brave => &[
                "brave-browser.desktop",
                "brave-browser-stable.desktop",
                "com.brave.Browser.desktop",
            ],
            Self::Edge => &[
                "microsoft-edge.desktop",
                "microsoft-edge-stable.desktop",
                "com.microsoft.Edge.desktop",
            ],
            Self::Opera => &["opera.desktop", "com.opera.Opera.desktop"],
            Self::Vivaldi => &[
                "vivaldi.desktop",
                "vivaldi-stable.desktop",
                "com.vivaldi.Vivaldi.desktop",
            ],
            Self::Yandex => &[
                "yandex-browser.desktop",
                "yandex-browser-stable.desktop",
                "ru.yandex.Browser.desktop",
            ],
            Self::DuckDuckGo => &[
                "duckduckgo.desktop",
                "com.duckduckgo.DesktopBrowser.desktop",
            ],
        }
    }

    /// Proporciona el nombre del directorio del navegador para construir sus ubicaciones de
    /// datos.
    fn data_dir_name(&self) -> &'static str {
        match self {
            Self::Firefox => "mozilla/firefox",
            Self::Chrome => "google-chrome",
            Self::Chromium => "chromium",
            Self::Brave => "BraveSoftware/Brave-Browser",
            Self::Edge => "microsoft-edge",
            Self::Opera => "opera",
            Self::Vivaldi => "vivaldi",
            Self::Yandex => "yandex-browser",
            Self::DuckDuckGo => "duckduckgo",
        }
    }

    /// Proporciona el identificador Flatpak para localizar instalaciones aisladas del
    /// navegador.
    fn flatpak_id(&self) -> &'static str {
        match self {
            Self::Firefox => "org.mozilla.firefox",
            Self::Chrome => "com.google.Chrome",
            Self::Chromium => "org.chromium.Chromium",
            Self::Brave => "com.brave.Browser",
            Self::Edge => "com.microsoft.Edge",
            Self::Opera => "com.opera.Opera",
            Self::Vivaldi => "com.vivaldi.Vivaldi",
            Self::Yandex => "ru.yandex.Browser",
            Self::DuckDuckGo => "com.duckduckgo.DesktopBrowser",
        }
    }

    /// Construye las raíces de caché nativas y aisladas para analizar todas las instalaciones
    /// conocidas.
    pub fn cache_roots(&self) -> Vec<PathBuf> {
        let name = self.data_dir_name();
        let mut roots = Vec::new();
        if let Some(cache) = dirs::cache_dir() {
            roots.push(cache.join(name));
        }
        if let Some(home) = dirs::home_dir() {
            roots.push(
                home.join(".var/app")
                    .join(self.flatpak_id())
                    .join("cache")
                    .join(name),
            );
            match self {
                Self::Firefox => roots.push(home.join("snap/firefox/common/.cache").join(name)),
                Self::Chromium => roots.push(home.join("snap/chromium/common/.cache").join(name)),
                _ => {}
            }
        }
        roots
    }

    /// Busca evidencia de instalación para ofrecer reglas de los navegadores disponibles.
    pub fn is_installed(&self) -> bool {
        // Se exige deliberadamente un ejecutable o un lanzador. Un perfil obsoleto
        // por sí solo no debe hacer que un navegador no instalado aparezca en Ajustes.
        self.has_executable() || self.has_desktop_entry()
    }

    /// Comprueba si un ejecutable está disponible para detectar una instalación utilizable.
    fn has_executable(&self) -> bool {
        std::env::var_os("PATH")
            .map(|path| {
                std::env::split_paths(&path).any(|directory| {
                    self.executable_names()
                        .iter()
                        .any(|name| directory.join(name).is_file())
                })
            })
            .unwrap_or(false)
    }

    /// Busca un lanzador del navegador para reconocer instalaciones registradas en el
    /// escritorio.
    fn has_desktop_entry(&self) -> bool {
        let mut data_roots = Vec::new();
        if let Some(data_home) = dirs::data_dir() {
            data_roots.push(data_home.clone());
            data_roots.push(data_home.join("flatpak/exports/share"));
        }

        if let Some(data_dirs) = std::env::var_os("XDG_DATA_DIRS") {
            data_roots.extend(std::env::split_paths(&data_dirs));
        } else {
            data_roots.extend([
                PathBuf::from("/usr/local/share"),
                PathBuf::from("/usr/share"),
            ]);
        }

        // Instalaciones de Flatpak y Snap para todo el sistema.
        data_roots.extend([
            PathBuf::from("/var/lib/flatpak/exports/share"),
            PathBuf::from("/var/lib/snapd/desktop"),
        ]);

        data_roots.into_iter().any(|root| {
            let applications = root.join("applications");
            self.desktop_file_names()
                .iter()
                .any(|name| applications.join(name).is_file())
        })
    }

    /// Construye las ubicaciones de configuración para localizar los perfiles del navegador.
    pub fn config_roots(&self) -> Vec<PathBuf> {
        let Some(home) = dirs::home_dir() else {
            return Vec::new();
        };
        let flatpak = home.join(".var/app").join(self.flatpak_id());

        match self {
            Self::Firefox => vec![
                home.join(".mozilla/firefox"),
                flatpak.join(".mozilla/firefox"),
                home.join("snap/firefox/common/.mozilla/firefox"),
            ],
            _ => {
                let name = self.data_dir_name();
                let mut roots = Vec::new();
                if let Some(config) = dirs::config_dir() {
                    roots.push(config.join(name));
                }
                roots.push(flatpak.join("config").join(name));
                if *self == Self::Chromium {
                    roots.push(home.join("snap/chromium/common/chromium"));
                }
                roots
            }
        }
    }

    /// Reúne las variantes disponibles para recorrerlas de forma consistente.
    pub fn all() -> &'static [BrowserType] {
        &[
            Self::Firefox,
            Self::Chrome,
            Self::Chromium,
            Self::Brave,
            Self::Edge,
            Self::Opera,
            Self::Vivaldi,
            Self::Yandex,
            Self::DuckDuckGo,
        ]
    }

    /// Reúne los nombres de proceso para detectar navegadores en ejecución.
    pub fn process_names(&self) -> &'static [&'static str] {
        match self {
            Self::Firefox => &["firefox", "firefox-bin", "firefox-esr"],
            Self::Chrome => &["chrome"],
            // Los procesos del Chromium de Snap se llaman `chrome`.
            Self::Chromium => &["chromium", "chromium-browser", "chrome"],
            Self::Brave => &["brave"],
            Self::Edge => &["msedge"],
            Self::Opera => &["opera"],
            Self::Vivaldi => &["vivaldi", "vivaldi-bin"],
            Self::Yandex => &["yandex_browser"],
            Self::DuckDuckGo => &["duckduckgo"],
        }
    }

    /// Comprueba los procesos del navegador para evitar limpiar datos que siguen en uso.
    pub fn is_running(&self) -> bool {
        Self::running_browsers().contains(self)
    }

    /// Recorre los procesos una sola vez para obtener todos los navegadores activos sin repetir
    /// consultas de /proc.
    pub fn running_browsers() -> HashSet<BrowserType> {
        // Asigna cada nombre de proceso conocido a sus navegadores, sin distinguir
        // mayúsculas. Un nombre puede pertenecer a varios navegadores (`chrome`); entonces
        // todos se tratan como en ejecución, lo que como mucho omite la limpieza.
        let mut name_to_browsers: HashMap<String, Vec<BrowserType>> = HashMap::new();
        for browser in Self::all() {
            for name in browser.process_names() {
                name_to_browsers
                    .entry(Self::comm_key(name))
                    .or_default()
                    .push(*browser);
            }
        }

        let mut running: HashSet<BrowserType> = HashSet::new();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return running;
        };

        for entry in entries.flatten() {
            // Detenerse antes si ya encontramos todos los navegadores conocidos.
            if running.len() == Self::all().len() {
                break;
            }

            let name = entry.file_name();
            let name_str = name.to_string_lossy();

            // Solo comprobar directorios numéricos (PID)
            if !name_str.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }

            let comm_path = entry.path().join("comm");
            if let Ok(comm) = std::fs::read_to_string(&comm_path) {
                if let Some(browsers) = name_to_browsers.get(&Self::comm_key(comm.trim())) {
                    running.extend(browsers.iter().copied());
                }
            }
        }

        running
    }

    /// Normaliza el nombre de proceso al límite de comm de Linux para comparar nombres
    /// truncados.
    fn comm_key(name: &str) -> String {
        const COMM_LEN: usize = 15;
        let name = name.to_ascii_lowercase();
        let mut end = name.len().min(COMM_LEN);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        name[..end].to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BrowserDataType {
    Cache,
    SiteData,
    CrashReports,
    History,
    Cookies,
    DownloadHistory,
}

impl BrowserDataType {
    /// Proporciona el nombre legible del elemento para mostrarlo en la interfaz.
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Cache => "Cache",
            Self::SiteData => "Website Storage",
            Self::CrashReports => "Crash Reports",
            Self::History => "History",
            Self::Cookies => "Cookies",
            Self::DownloadHistory => "Download History",
        }
    }

    /// Explica el alcance del elemento para ayudar al usuario a decidir si debe seleccionarlo.
    pub fn description(&self) -> &'static str {
        match self {
            Self::Cache => "Temporary files stored locally. Safe to delete.",
            Self::SiteData => {
                "Offline website data and local storage. May sign you out of some sites."
            }
            Self::CrashReports => "Diagnostic crash files. Safe to delete.",
            Self::History => "Record of visited websites. Cannot be recovered.",
            Self::Cookies => "Login sessions and preferences. Will log you out of websites.",
            Self::DownloadHistory => {
                "List of downloaded files. Does not delete the files themselves."
            }
        }
    }

    /// Identifica categorías con datos personales para aplicar la política de limpieza
    /// correspondiente.
    pub fn is_sensitive(&self) -> bool {
        matches!(self, Self::Cookies | Self::History | Self::SiteData)
    }

    /// Indica si la regla requiere recorrer subdirectorios para abarcar todo su contenido
    /// objetivo.
    pub fn recurse_directories(&self) -> bool {
        matches!(self, Self::Cache | Self::SiteData | Self::CrashReports)
    }

    /// Proporciona las rutas relativas de la categoría para limitar la limpieza a los datos
    /// elegidos.
    pub fn relative_paths(&self, browser: BrowserType) -> &'static [&'static str] {
        match browser {
            BrowserType::Firefox => match self {
                Self::Cache => &["*/cache2", "*/startupCache"],
                Self::SiteData => &["*/storage/default", "*/storage/temporary"],
                Self::CrashReports => &["Crash Reports/pending", "*/minidumps"],
                Self::History => &["*/places.sqlite"],
                Self::Cookies => &["*/cookies.sqlite"],
                Self::DownloadHistory => &["*/downloads.sqlite"],
            },
            BrowserType::Chrome
            | BrowserType::Chromium
            | BrowserType::Brave
            | BrowserType::Edge
            | BrowserType::Opera
            | BrowserType::Vivaldi
            | BrowserType::Yandex
            | BrowserType::DuckDuckGo => match self {
                Self::Cache => &[
                    "Cache",
                    "*/Cache",
                    "Code Cache",
                    "*/Code Cache",
                    "GPUCache",
                    "*/GPUCache",
                    "GrShaderCache",
                    "*/GrShaderCache",
                    "GraphiteDawnCache",
                    "*/GraphiteDawnCache",
                ],
                Self::SiteData => &[
                    "Local Storage",
                    "Session Storage",
                    "IndexedDB",
                    "Service Worker",
                    "WebStorage",
                    "*/Local Storage",
                    "*/Session Storage",
                    "*/IndexedDB",
                    "*/Service Worker",
                    "*/WebStorage",
                ],
                Self::CrashReports => {
                    &["Crash Reports", "Crashpad", "*/Crash Reports", "*/Crashpad"]
                }
                Self::History => &["History", "*/History"],
                Self::Cookies => &[
                    "Cookies",
                    "Network/Cookies",
                    "*/Cookies",
                    "*/Network/Cookies",
                ],
                Self::DownloadHistory => &["History", "*/History"],
            },
        }
    }

    /// Reúne las variantes disponibles para recorrerlas de forma consistente.
    pub fn all() -> &'static [BrowserDataType] {
        &[
            Self::Cache,
            Self::SiteData,
            Self::CrashReports,
            Self::History,
            Self::Cookies,
            Self::DownloadHistory,
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowserRule {
    pub id: Uuid,
    pub browser: BrowserType,
    pub data_type: BrowserDataType,
    pub enabled: bool,
    pub custom_path: Option<PathBuf>,
}

impl BrowserRule {
    /// Inicializa el estado y las dependencias de este componente para gestionar las reglas de
    /// navegadores.
    pub fn new(browser: BrowserType, data_type: BrowserDataType) -> Self {
        Self {
            id: Uuid::new_v4(),
            browser,
            data_type,
            enabled: false,
            custom_path: None,
        }
    }

    /// Obtiene las rutas aplicables, respetando las ubicaciones personalizadas cuando existen.
    pub fn effective_paths(&self) -> Vec<PathBuf> {
        if let Some(custom) = &self.custom_path {
            return vec![custom.clone()];
        }
        if self.data_type == BrowserDataType::Cache {
            self.browser.cache_roots()
        } else {
            self.browser.config_roots()
        }
    }

    /// Construye las reglas iniciales para ofrecer objetivos de limpieza conocidos.
    pub fn defaults() -> Vec<Self> {
        let mut rules = Vec::new();
        for browser in BrowserType::all() {
            let installed = browser.is_installed();
            for data_type in BrowserDataType::all() {
                let mut rule = Self::new(*browser, *data_type);
                rule.enabled = installed && *data_type == BrowserDataType::Cache;
                rules.push(rule);
            }
        }
        rules
    }

    /// Proporciona el nombre legible del elemento para mostrarlo en la interfaz.
    pub fn display_name(&self) -> String {
        format!(
            "{} - {}",
            self.browser.display_name(),
            self.data_type.display_name()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifica que los procesos de navegador se reconocen aunque Linux trunque su nombre.
    #[test]
    fn process_names_match_truncated_comm() {
        assert_eq!(
            BrowserType::comm_key("chromium-browser"),
            BrowserType::comm_key("chromium-browse")
        );
        assert_eq!(BrowserType::comm_key("Firefox"), "firefox");
        assert!(BrowserType::Vivaldi
            .process_names()
            .contains(&"vivaldi-bin"));
        assert!(BrowserType::Chromium.process_names().contains(&"chrome"));
    }

    /// Verifica que cada navegador incluye sus ubicaciones Flatpak conocidas.
    #[test]
    fn every_browser_includes_its_flatpak_locations() {
        let home = dirs::home_dir().expect("tests need a home directory");
        for browser in BrowserType::all() {
            let sandbox = home.join(".var/app").join(browser.flatpak_id());
            assert!(
                browser
                    .cache_roots()
                    .iter()
                    .any(|root| root.starts_with(sandbox.join("cache"))),
                "{browser:?} is missing its Flatpak cache root"
            );
            assert!(
                browser
                    .config_roots()
                    .iter()
                    .any(|root| root.starts_with(&sandbox)),
                "{browser:?} is missing its Flatpak profile root"
            );
        }
    }

    /// Verifica que las rutas nativas mantienen prioridad en la lista de ubicaciones.
    #[test]
    fn native_locations_stay_first() {
        let home = dirs::home_dir().expect("tests need a home directory");
        assert_eq!(
            BrowserType::Firefox.config_roots()[0],
            home.join(".mozilla/firefox")
        );
        let cache = dirs::cache_dir().expect("tests need a cache directory");
        assert_eq!(
            BrowserType::Chrome.cache_roots()[0],
            cache.join("google-chrome")
        );
    }

    /// Verifica que Firefox y Chromium incluyen sus ubicaciones Snap.
    #[test]
    fn snap_locations_are_known_for_firefox_and_chromium() {
        let home = dirs::home_dir().expect("tests need a home directory");
        assert!(BrowserType::Firefox
            .config_roots()
            .contains(&home.join("snap/firefox/common/.mozilla/firefox")));
        assert!(BrowserType::Chromium
            .config_roots()
            .contains(&home.join("snap/chromium/common/chromium")));
    }

    /// Verifica que una ruta personalizada sustituye a todas las ubicaciones predeterminadas.
    #[test]
    fn a_custom_path_replaces_every_default_location() {
        let mut rule = BrowserRule::new(BrowserType::Chrome, BrowserDataType::Cookies);
        rule.custom_path = Some(PathBuf::from("/srv/profiles/chrome"));
        assert_eq!(
            rule.effective_paths(),
            vec![PathBuf::from("/srv/profiles/chrome")]
        );
    }
}
