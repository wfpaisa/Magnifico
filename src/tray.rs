//! Integración con la bandeja del sistema mediante StatusNotifierItem.
//!
//! KDE lo admite de forma nativa. GNOME requiere la extensión AppIndicator
//! and KStatusNotifierItem Support.
//!
//! El icono viaja al anfitrión como `IconPixmap` (ARGB32 sin procesar,
//! rasterizado desde el SVG simbólico integrado en el binario) en lugar de un
//! simple `IconName`. La búsqueda por nombre no es fiable: cada anfitrión la
//! implementa de manera distinta y la mayoría solo sondea
//! `<tema>/<tamaño>/{apps,status,panel}/`, de modo que un icono que vive en
//! `<tema>/symbolic/apps/` nunca se encuentra y la bandeja muestra un hueco
//! vacío. Enviar los píxeles hace que el icono sea independiente de las reglas
//! de búsqueda del anfitrión, de las cachés de iconos y de si la aplicación
//! está instalada o no. `icon_name` e `icon_theme_path` se mantienen como vía
//! secundaria para los anfitriones que prefieren resolver —y recolorear— por
//! sí mismos un icono temático.
//!
//! Como el pixmap se pre-renderiza, su color lo elegimos nosotros. Se fija al
//! primer plano del panel en lugar del esquema de colores de la aplicación —
//! ver [`TRAY_FOREGROUND`] para saber por qué basarlo en
//! `StyleManager::is_dark()` era un error. Los anfitriones que resuelven
//! `icon_name` recolorean el icono por su cuenta mediante el marcado
//! `currentColor` del SVG.

use ksni::menu::{MenuItem, StandardItem};
use ksni::{Tray, TrayMethods};

/// Arte monocromo de la bandeja. El SVG simbólico es la única fuente de
/// verdad — editarlo cambia lo que dibuja la bandeja, sin ningún paso de
/// exportación que olvidar.
const TRAY_SVG: &str =
    include_str!("../data/icons/hicolor/symbolic/apps/io.github.wfpaisa.Magnifico-symbolic.svg");

/// Arte lineal para las entradas del menú contextual, copiado del conjunto de
/// iconos externo. Se pintan con `currentColor`, que librsvg no puede resolver
/// por sí mismo, así que [`render_menu_icon`] sustituye un color concreto
/// antes de rasterizar.
const MENU_OPEN_SVG: &str = include_str!("../data/icons/tray/open.svg");
const MENU_CLEAN_SVG: &str = include_str!("../data/icons/tray/clean.svg");
const MENU_CLOSE_SVG: &str = include_str!("../data/icons/tray/close.svg");

/// Lado, en píxeles, del PNG enviado para cada entrada del menú.
const MENU_ICON_SIZE: i32 = 32;

/// Tamaños ofrecidos al anfitrión para que elija el que coincide con su panel
/// en lugar de reescalar un único mapa de bits.
const TRAY_SIZES: [i32; 6] = [16, 22, 24, 32, 48, 64];

/// Primer plano con el que se rasteriza el pixmap de la bandeja.
///
/// Fijado deliberadamente en lugar de derivarlo del esquema de colores de la
/// aplicación. Un panel StatusNotifier no es la ventana de la aplicación: la
/// barra superior de GNOME y el panel predeterminado de KDE son oscuros, se
/// use o no el modo claro del escritorio, así que basar el glifo en
/// `StyleManager::is_dark()` pintaba un icono oscuro sobre un panel oscuro.
/// También se leía durante `startup()`, antes de que libadwaita asentara el
/// esquema, por lo que informaba claro en un escritorio oscuro y nunca se
/// corregía porque no llegaba ningún cambio de esquema.
///
/// Los anfitriones que resuelven `icon_name` siguen recoloreando el icono por
/// su cuenta — para eso está el marcado `currentColor` del SVG. Esta constante
/// solo gobierna el pixmap que entregamos a los anfitriones que no lo hacen.
const TRAY_FOREGROUND: &str = "#ffffff";

#[derive(Debug, Clone, Copy)]
pub enum TrayAction {
    Open,
    Clean,
    Close,
}

#[derive(Debug, Clone, Copy)]
pub enum TrayStatus {
    Available,
    Unavailable,
}

#[derive(Debug, Clone)]
pub enum TrayCmd {
    Enable,
    Disable,
    /// Reemplaza el arte rasterizado, por ejemplo tras un cambio entre claro y oscuro.
    SetIcons(Vec<ksni::Icon>),
}

/// Bytes PNG para las entradas del menú (`icon-data` de `dbusmenu`). Vacío cuando
/// falló la rasterización, lo que simplemente deja esa entrada sin icono.
#[derive(Debug, Clone, Default)]
pub struct MenuIcons {
    open: Vec<u8>,
    clean: Vec<u8>,
    close: Vec<u8>,
}

struct MagnificoTray {
    tx: async_channel::Sender<TrayAction>,
    status_tx: async_channel::Sender<TrayStatus>,
    icon_name: String,
    /// Rasterizado en el hilo principal; `ksni::Icon` son datos planos, así que se
    /// traslada al hilo de la bandeja junto con la estructura.
    icons: Vec<ksni::Icon>,
    menu_icons: MenuIcons,
}

impl MagnificoTray {
    /// Envía la acción de la bandeja al controlador para ejecutarla en el flujo de la
    /// aplicación.
    fn emit(&self, action: TrayAction) {
        let _ = self.tx.try_send(action);
    }
}

/// Prepara el SVG con el color del panel para que el icono siga siendo visible con cualquier
/// tema de la aplicación.
fn panel_svg() -> String {
    TRAY_SVG.replace("#ffffff", TRAY_FOREGROUND)
}

/// Rasteriza el SVG mediante gdk-pixbuf en ARGB32 de red, con filas sin relleno, para entregar
/// el formato requerido por IconPixmap; si falla, el panel recurre al nombre del icono.
fn render_icon(svg: &[u8], size: i32) -> Option<ksni::Icon> {
    use gtk4::gdk_pixbuf::PixbufLoader;
    use gtk4::prelude::PixbufLoaderExt;

    let loader = PixbufLoader::with_type("svg").ok()?;
    // Debe fijarse antes de escribir los datos: escala el SVG durante el análisis
    // en lugar de remuestrear un mapa de bits después, así cada tamaño se mantiene nítido.
    loader.set_size(size, size);
    loader.write(svg).ok()?;
    loader.close().ok()?;

    let pixbuf = loader.pixbuf()?;
    let pixbuf = if pixbuf.has_alpha() {
        pixbuf
    } else {
        pixbuf.add_alpha(false, 0, 0, 0).ok()?
    };

    let (width, height) = (pixbuf.width() as usize, pixbuf.height() as usize);
    let channels = pixbuf.n_channels() as usize;
    let rowstride = pixbuf.rowstride() as usize;
    // SAFETY: el pixbuf es propiedad de esta función y no se muta ni se
    // comparte mientras el segmento está vivo.
    let pixels = unsafe { pixbuf.pixels() };

    let mut data = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        let row = &pixels[y * rowstride..y * rowstride + width * channels];
        for px in row.chunks_exact(channels) {
            // RGBA -> ARGB
            data.extend_from_slice(&[px[3], px[0], px[1], px[2]]);
        }
    }

    Some(ksni::Icon {
        width: width as i32,
        height: height as i32,
        data,
    })
}

/// Genera los tamaños de icono requeridos por la bandeja; debe llamarse en el hilo principal de
/// GTK porque utiliza gdk-pixbuf.
pub fn render_tray_icons() -> Vec<ksni::Icon> {
    let svg = panel_svg();
    TRAY_SIZES
        .iter()
        .filter_map(|&size| render_icon(svg.as_bytes(), size))
        .collect()
}

/// Rasteriza el icono del menú como PNG con el color fijo del panel para mantenerlo visible con
/// independencia del tema de la aplicación.
fn render_menu_icon(svg: &str) -> Vec<u8> {
    use gtk4::gdk_pixbuf::PixbufLoader;
    use gtk4::prelude::PixbufLoaderExt;

    let svg = svg.replace("currentColor", TRAY_FOREGROUND);
    let render = || -> Option<Vec<u8>> {
        let loader = PixbufLoader::with_type("svg").ok()?;
        loader.set_size(MENU_ICON_SIZE, MENU_ICON_SIZE);
        loader.write(svg.as_bytes()).ok()?;
        loader.close().ok()?;
        loader.pixbuf()?.save_to_bufferv("png", &[]).ok()
    };
    render().unwrap_or_default()
}

/// Prepara los iconos del menú en el hilo principal de GTK para no usar gdk-pixbuf desde el
/// servicio de bandeja.
pub fn render_menu_icons() -> MenuIcons {
    MenuIcons {
        open: render_menu_icon(MENU_OPEN_SVG),
        clean: render_menu_icon(MENU_CLEAN_SVG),
        close: render_menu_icon(MENU_CLOSE_SVG),
    }
}

impl Tray for MagnificoTray {
    /// Proporciona el identificador del servicio para registrar la bandeja en el escritorio.
    fn id(&self) -> String {
        crate::APP_ID.to_string()
    }

    /// Proporciona el título visible para identificar este elemento en la interfaz.
    fn title(&self) -> String {
        crate::APP_NAME.to_string()
    }

    /// Selecciona el nombre del icono que representa este elemento en la interfaz.
    fn icon_name(&self) -> String {
        self.icon_name.clone()
    }

    /// Construye el texto emergente para identificar la aplicación desde el panel.
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip {
            title: crate::APP_NAME.to_string(),
            icon_name: self.icon_name.clone(),
            icon_pixmap: self.icons.clone(),
            ..Default::default()
        }
    }

    /// Devuelve la primera raíz de tema que contiene el icono para ofrecer un respaldo válido a
    /// los paneles que resuelven su nombre.
    fn icon_theme_path(&self) -> String {
        // Un directorio *base*: el que contiene `hicolor/`, no `hicolor`
        // en sí. `Gtk.IconTheme.append_search_path` y `themeSearchPaths` de Qt
        // esperan una base; si se les da un directorio de tema, leen
        // `symbolic/` y `scalable/` como si fueran nombres de tema, y
        // la búsqueda no encuentra nada en silencio.
        let bases = [
            "/usr/share/icons".to_string(),
            "/usr/local/share/icons".to_string(),
            format!("{}/icons", glib::user_data_dir().to_string_lossy()),
            format!("{}/data/icons", env!("CARGO_MANIFEST_DIR")),
        ];

        let icon = format!("{}-symbolic.svg", crate::APP_ID);
        bases
            .iter()
            .find(|base| {
                ["hicolor/symbolic/apps", "hicolor/scalable/apps"]
                    .iter()
                    .any(|dir| std::path::Path::new(base).join(dir).join(&icon).is_file())
            })
            .cloned()
            .unwrap_or_default()
    }

    /// Entrega los píxeles del icono sin consultas al tema del panel; si la rasterización
    /// falla, devuelve una lista vacía para activar el respaldo por nombre.
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        self.icons.clone()
    }

    /// Emite la acción de apertura para presentar la ventana cuando se pulsa el icono de
    /// bandeja.
    fn activate(&mut self, _x: i32, _y: i32) {
        self.emit(TrayAction::Open);
    }

    /// Registra la disponibilidad del observador para seguir el estado de integración con el
    /// panel.
    fn watcher_online(&self) {
        let _ = self.status_tx.try_send(TrayStatus::Available);
    }

    /// Registra la desconexión del observador para reflejar que el panel ya no está disponible.
    fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
        let _ = self.status_tx.try_send(TrayStatus::Unavailable);
        true
    }

    /// Construye las acciones del menú de bandeja para abrir, limpiar o salir de la aplicación.
    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: crate::i18n::tr("Open Magnífico"),
                icon_data: self.menu_icons.open.clone(),
                activate: Box::new(|tray: &mut Self| tray.emit(TrayAction::Open)),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: crate::i18n::tr("Clean"),
                icon_data: self.menu_icons.clean.clone(),
                activate: Box::new(|tray: &mut Self| tray.emit(TrayAction::Clean)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: crate::i18n::tr("Close"),
                icon_data: self.menu_icons.close.clone(),
                activate: Box::new(|tray: &mut Self| tray.emit(TrayAction::Close)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Inicia el servicio StatusNotifierItem para integrar la aplicación en el panel del
/// escritorio.
pub fn start_tray_service(
    initial_icons: Vec<ksni::Icon>,
    menu_icons: MenuIcons,
) -> (
    async_channel::Sender<TrayCmd>,
    async_channel::Receiver<TrayAction>,
    async_channel::Receiver<TrayStatus>,
) {
    let (action_tx, action_rx) = async_channel::unbounded::<TrayAction>();
    let (status_tx, status_rx) = async_channel::unbounded::<TrayStatus>();
    let (cmd_tx, cmd_rx) = async_channel::unbounded::<TrayCmd>();

    crate::runtime().spawn(async move {
        let mut handle: Option<ksni::Handle<MagnificoTray>> = None;
        // Se conserva para que una bandeja habilitada *después* de un cambio de tema
        // siga arrancando con el arte correcto.
        let mut icons = initial_icons;

        while let Ok(command) = cmd_rx.recv().await {
            match command {
                TrayCmd::Enable if handle.is_none() => {
                    let tray = MagnificoTray {
                        tx: action_tx.clone(),
                        status_tx: status_tx.clone(),
                        icon_name: tray_icon_name(),
                        icons: icons.clone(),
                        menu_icons: menu_icons.clone(),
                    };
                    match tray.spawn().await {
                        Ok(new_handle) => {
                            tracing::info!("System tray registered");
                            let _ = status_tx.try_send(TrayStatus::Available);
                            handle = Some(new_handle);
                        }
                        Err(error) => {
                            tracing::warn!("System tray unavailable (no SNI host?): {error}");
                            let _ = status_tx.try_send(TrayStatus::Unavailable);
                        }
                    }
                }
                TrayCmd::Disable => {
                    if let Some(active_handle) = handle.take() {
                        active_handle.shutdown().await;
                        tracing::info!("System tray removed");
                    }
                    let _ = status_tx.try_send(TrayStatus::Unavailable);
                }
                TrayCmd::SetIcons(new_icons) => {
                    // Un conjunto vacío significa que la rasterización falló; conservar el
                    // arte antiguo es mejor que dejar vacío el hueco de la bandeja.
                    if new_icons.is_empty() {
                        continue;
                    }
                    icons = new_icons;
                    if let Some(active_handle) = handle.as_ref() {
                        let next = icons.clone();
                        active_handle
                            .update(move |tray: &mut MagnificoTray| tray.icons = next)
                            .await;
                    }
                }
                TrayCmd::Enable => {}
            }
        }

        if let Some(active_handle) = handle.take() {
            active_handle.shutdown().await;
        }
    });

    (cmd_tx, action_rx, status_rx)
}

/// Selecciona el icono simbólico de la bandeja para mantener una identidad visual estable.
fn tray_icon_name() -> String {
    // Los anfitriones StatusNotifier solo aplican el color de primer plano del panel
    // cuando resuelven un icono simbólico a través del tema de iconos actual. Pasar una
    // ruta absoluta del SVG hace que GNOME AppIndicator lo trate como una imagen ya
    // renderizada, dejando intacto su relleno original en paneles oscuros.
    // El icono se instala en hicolor/symbolic/apps por cada paquete.
    format!("{}-symbolic", crate::APP_ID)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Construye una bandeja de prueba para comprobar sus propiedades sin iniciar el servicio
    /// real.
    fn test_tray(icons: Vec<ksni::Icon>) -> MagnificoTray {
        let (tx, _rx) = async_channel::unbounded();
        let (status_tx, _status_rx) = async_channel::unbounded();
        MagnificoTray {
            tx,
            status_tx,
            icon_name: tray_icon_name(),
            icons,
            menu_icons: render_menu_icons(),
        }
    }

    /// Verifica que el SVG simbólico utiliza únicamente el color actual.
    #[test]
    fn symbolic_source_paints_with_current_color_only() {
        assert!(TRAY_SVG.contains("color=\"#ffffff\""));
        assert!(TRAY_SVG.contains("ColorScheme-Text"));
        // Un icono lineal: el contorno se pinta, el interior queda transparente.
        assert!(TRAY_SVG.contains("fill=\"none\""));
        assert!(TRAY_SVG.contains("stroke=\"currentColor\""));
    }

    /// Verifica que el inicio del SVG sigue siendo reconocible por el detector de formato.
    #[test]
    fn svg_root_element_stays_within_the_format_sniffing_window() {
        let offset = TRAY_SVG
            .find("<svg")
            .expect("symbolic icon has a root element");
        assert!(
            offset < 256,
            "`<svg` starts at byte {offset}; keep comments inside the root element"
        );
    }

    /// Verifica que el icono de bandeja usa el color del panel con independencia del tema de la
    /// aplicación.
    #[test]
    fn tray_glyph_is_panel_foreground_not_app_theme() {
        // Regresión: el glifo seguía a StyleManager::is_dark(), que pintaba
        // un icono oscuro sobre la barra superior de GNOME, siempre oscura.
        let svg = panel_svg();
        assert!(svg.contains(TRAY_FOREGROUND));
        assert!(
            !svg.contains("#2e3436"),
            "the tray glyph must not be rendered in a dark app-theme foreground"
        );
    }

    /// Obtiene el primer píxel completamente opaco del búfer ARGB32 como RGB para verificar el
    /// color real del icono.
    fn first_opaque_pixel(icon: &ksni::Icon) -> Option<(u8, u8, u8)> {
        icon.data
            .as_chunks::<4>()
            .0
            .iter()
            .find(|px| px[0] == 0xff)
            .map(|px| (px[1], px[2], px[3]))
    }

    /// Verifica que los píxeles del icono rasterizado utilizan el color del panel.
    #[test]
    fn rasterised_tray_icon_is_drawn_in_the_panel_foreground() {
        let icons = render_tray_icons();

        // Sin cargador de SVG (librsvg) en esta máquina: la bandeja recurre a
        // `icon_name` y no hay nada que verificar sobre los píxeles.
        if icons.is_empty() {
            eprintln!("skipped: gdk-pixbuf has no SVG loader");
            return;
        }

        assert_eq!(icons.len(), TRAY_SIZES.len());
        for (icon, &size) in icons.iter().zip(TRAY_SIZES.iter()) {
            assert_eq!((icon.width, icon.height), (size, size));
            assert_eq!(icon.data.len(), (size * size * 4) as usize);
        }

        // El contorno fino solo alcanza la opacidad total en los tamaños mayores.
        let largest = icons.last().expect("at least one size");
        let drawn = first_opaque_pixel(largest).expect("icon draws something");
        assert_eq!(
            drawn,
            (0xff, 0xff, 0xff),
            "the tray glyph must be white; a dark glyph disappears on GNOME's \
             always-dark top bar"
        );
    }

    /// Verifica que la bandeja utiliza un icono simbólico y las acciones del menú incluyen
    /// imágenes PNG.
    #[test]
    fn tray_uses_symbolic_icon_and_menu_actions_carry_png_icons() {
        let tray = test_tray(Vec::new());

        assert_eq!(tray.id(), "io.github.wfpaisa.Magnifico");
        assert_eq!(tray.title(), "Magnífico");
        assert_eq!(tray.tool_tip().title, "Magnífico");
        assert_eq!(tray.icon_name(), "io.github.wfpaisa.Magnifico-symbolic");
        assert!(!tray.icon_name().contains('/'));

        let menu = tray.menu();
        assert_eq!(menu.len(), 4);
        for (index, expected_label) in [(0, "Open Magnífico"), (1, "Clean"), (3, "Close")] {
            let MenuItem::Standard(item) = &menu[index] else {
                panic!("expected a standard menu item at index {index}");
            };
            assert_eq!(item.label, expected_label);
            assert!(item.icon_name.is_empty());
            // Sin cargador de SVG en esta máquina: la entrada simplemente no tiene icono.
            if !item.icon_data.is_empty() {
                assert_eq!(&item.icon_data[1..4], b"PNG");
            }
        }
        assert!(matches!(menu[2], MenuItem::Separator));
    }
}
