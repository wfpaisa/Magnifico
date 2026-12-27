// Sidebar layout adapted from Purge (MIT, © 2026 Jithin Sabu); see THIRD_PARTY_LICENSES.md.
use crate::storage::Storage;
use crate::theme;
use crate::ui::{CleanupLogPage, DashboardPage, SettingsPage, StorageAnalyzerPage};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;
use libadwaita::subclass::prelude::*;
use std::cell::{Cell, RefCell};
use std::sync::Arc;

/// Elementos de navegación de la barra lateral
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavItem {
    Dashboard,
    StorageAnalyzer,
    LargeFiles,
    SystemCleanup,
    Browsers,
    Applications,
    UserSystem,
    AiModels,
    Games,
    Settings,
}

impl NavItem {
    /// Selecciona el nombre del icono que representa este elemento en la interfaz.
    pub fn icon_name(&self) -> &'static str {
        match self {
            Self::Dashboard => "pc-view-grid-symbolic",
            Self::Browsers => "pc-drive-harddisk-symbolic",
            Self::Applications => "pc-view-grid-symbolic",
            Self::StorageAnalyzer => "pc-drive-harddisk-symbolic",
            Self::LargeFiles => "pc-edit-find-symbolic",
            Self::SystemCleanup => "pc-computer-symbolic",
            Self::UserSystem => "pc-applications-engineering-symbolic",
            Self::AiModels => "pc-magnifico-ai-symbolic",
            Self::Games => "pc-input-gaming-symbolic",
            Self::Settings => "pc-preferences-system-symbolic",
        }
    }

    /// Proporciona el título visible para identificar este elemento en la interfaz.
    pub fn title(&self) -> &'static str {
        match self {
            Self::Dashboard => "Overview",
            Self::Browsers => "App Caches",
            Self::Applications => "App Uninstaller",
            Self::StorageAnalyzer => "Storage Analyzer",
            Self::LargeFiles => "Large Files",
            Self::SystemCleanup => "System",
            Self::UserSystem => "Dev Tools",
            Self::AiModels => "AI Models",
            Self::Games => "Games",
            Self::Settings => "Settings",
        }
    }

    /// Asocia la opción de navegación con su página para seleccionar el contenido
    /// correspondiente.
    pub fn stack_name(&self) -> &'static str {
        match self {
            Self::Dashboard => "dashboard",
            Self::Browsers => "browsers",
            Self::Applications => "applications",
            Self::StorageAnalyzer => "storage-analyzer",
            Self::LargeFiles => "large-files",
            Self::SystemCleanup => "system-cleanup",
            Self::UserSystem => "dev-tools",
            Self::AiModels => "ai-models",
            Self::Games => "games",
            Self::Settings => "settings",
        }
    }

    /// Reúne las variantes disponibles para recorrerlas de forma consistente.
    pub fn all() -> &'static [NavItem] {
        &[
            Self::Dashboard,
            Self::Browsers,
            Self::UserSystem,
            Self::SystemCleanup,
            Self::LargeFiles,
            Self::Applications,
            Self::StorageAnalyzer,
            Self::AiModels,
            Self::Games,
        ]
    }
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct MainWindow {
        pub(super) about_page: RefCell<Option<super::super::about_page::AboutPage>>,
        pub shell: RefCell<Option<gtk4::Stack>>,
        pub cleaning: Cell<bool>,
        pub updating: Cell<bool>,
        /// Cifras de eliminación para la vista general que llegaron mientras la pantalla
        /// de progreso la cubría; se aplican cuando la página vuelve a estar en pantalla
        /// para que las celdas vuelen desde donde está el usuario.
        pub pending_overview: RefCell<Option<crate::services::removal_update::RemovalUpdate>>,
        pub app_monitor: RefCell<Option<gio::AppInfoMonitor>>,
        pub storage: RefCell<Option<Arc<Storage>>>,
        pub sidebar_box: RefCell<Option<gtk4::Box>>,
        pub content_stack: RefCell<Option<gtk4::Stack>>,
        pub sidebar_list: RefCell<Option<gtk4::ListBox>>,
        pub dashboard_page: RefCell<Option<DashboardPage>>,
        pub overview_page: RefCell<Option<super::super::overview_page::OverviewPage>>,
        pub(super) large_files_page:
            RefCell<Option<super::super::large_files_page::LargeFilesPage>>,
        pub(super) uninstaller_page:
            RefCell<Option<super::super::uninstaller_page::UninstallerPage>>,
        pub reviewing: Cell<bool>,
        pub(super) summary: RefCell<Option<crate::services::scan_cache::ScanSummary>>,
        pub(super) sidebar_spinners: RefCell<Vec<(NavItem, super::super::cleanup_fx::Spinner)>>,
        pub sidebar_sizes: RefCell<Vec<gtk4::Label>>,
        pub(super) clean_pages: RefCell<Vec<super::super::clean_list_page::CleanListPage>>,
        pub(super) review_store: RefCell<Option<super::super::review_scan_store::ReviewScanStore>>,
        pub(super) review_item_pages:
            RefCell<Vec<super::super::review_items_page::ReviewItemsPage>>,
        pub(super) optional_sizes: RefCell<Vec<(NavItem, gtk4::Label)>>,
        pub(super) clean_store: RefCell<Option<super::super::clean_scan_store::CleanScanStore>>,
        pub trash_label: RefCell<Option<gtk4::Label>>,
        pub report_button: RefCell<Option<gtk4::MenuButton>>,
        pub report_label: RefCell<Option<gtk4::Label>>,
        pub cleanup_log_page: RefCell<Option<CleanupLogPage>>,
        pub storage_analyzer_page: RefCell<Option<StorageAnalyzerPage>>,
        pub content_title: RefCell<Option<adw::WindowTitle>>,
        pub nav_rows: RefCell<Vec<(NavItem, gtk4::ListBoxRow)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MainWindow {
        const NAME: &'static str = "MagnificoMainWindow";
        type Type = super::MainWindow;
        type ParentType = adw::ApplicationWindow;
    }

    impl ObjectImpl for MainWindow {
        /// Completa la inicialización del objeto GTK y conecta su interfaz después de
        /// construirlo.
        fn constructed(&self) {
            self.parent_constructed();
        }
    }

    impl WidgetImpl for MainWindow {}
    impl WindowImpl for MainWindow {}
    impl ApplicationWindowImpl for MainWindow {}
    impl AdwApplicationWindowImpl for MainWindow {}
}

glib::wrapper! {
    pub struct MainWindow(ObjectSubclass<imp::MainWindow>)
        @extends gtk4::Widget, gtk4::Window, gtk4::ApplicationWindow, adw::ApplicationWindow,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl MainWindow {
    const SIDEBAR_EXPANDED_WIDTH: i32 = 260;

    /// Tamaño de la ventana la primera vez que se abre.
    const DEFAULT_SIZE: (i32, i32) = (1080, 760);

    /// Inicializa el estado y las dependencias de este componente para gestionar la navegación
    /// principal.
    pub fn new(app: &crate::application::MagnificoApplication, storage: Arc<Storage>) -> Self {
        // Reabrir con el tamaño con el que el usuario dejó la ventana.
        let (width, height) = storage
            .get_settings()
            .window_size
            .filter(|(w, h)| *w >= 600 && *h >= 480)
            .unwrap_or(Self::DEFAULT_SIZE);
        let monitor_width = gtk4::gdk::Display::default()
            .and_then(|d| d.monitors().item(0))
            .and_downcast::<gtk4::gdk::Monitor>()
            .map(|m| (m.geometry().width() - 32).max(600))
            .unwrap_or(Self::DEFAULT_SIZE.0);
        let width = width.min(monitor_width);
        // Al menos la altura predeterminada, para que todas las filas de la barra lateral
        // quepan cuando la pantalla lo permite.
        let monitor_height = gtk4::gdk::Display::default()
            .and_then(|d| d.monitors().item(0))
            .and_downcast::<gtk4::gdk::Monitor>()
            .map(|m| (m.geometry().height() - 64).max(480))
            .unwrap_or(Self::DEFAULT_SIZE.1);
        let height = height.max(Self::DEFAULT_SIZE.1).min(monitor_height);
        let window: Self = glib::Object::builder()
            .property("application", app)
            .property("title", crate::APP_NAME)
            .property("default-width", width)
            .property("default-height", height)
            .build();

        crate::theme::apply_blur(&window, storage.get_settings().window_blur);
        window.imp().storage.replace(Some(storage));
        window.setup_ui();
        window.setup_actions();
        window.watch_deleted_apps();
        window.sync_theme_preferences();
        window
    }

    /// Construye los controles y conecta sus acciones para que la página pueda usarse.
    fn setup_ui(&self) {
        super::selection_bus::reset();
        self.imp().clean_pages.borrow_mut().clear();
        self.imp().review_item_pages.borrow_mut().clear();
        let storage = self.imp().storage.borrow().as_ref().unwrap().clone();

        let summary = crate::services::scan_cache::snapshot();
        self.imp().summary.replace(summary.clone());
        // Cambiar el idioma reconstruye las páginas pero conserva los almacenes de
        // análisis, así que solo la primera construcción mide el disco.
        let first_build = self.imp().clean_store.borrow().is_none();

        // Distribución horizontal principal: un raíl de navegación oscuro y una
        // superficie de contenido más clara e ininterrumpida.
        let main_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        main_box.add_css_class("background");
        main_box.add_css_class("magnifico-window-layout");

        // === BARRA LATERAL ===
        let badge = gtk4::Button::new();
        let version = gtk4::Label::new(None);
        let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 9);
        line.append(&gtk4::Image::from_icon_name(
            "software-update-available-symbolic",
        ));
        let labels = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        let title = gtk4::Label::new(Some("Actualización disponible"));
        title.add_css_class("heading");
        version.add_css_class("caption");
        for label in [&title, &version] {
            label.set_xalign(0.0);
            label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            label.set_max_width_chars(22);
            labels.append(label);
        }
        labels.set_hexpand(true);
        line.append(&labels);
        line.append(&gtk4::Image::from_icon_name("go-next-symbolic"));
        badge.set_child(Some(&line));
        badge.add_css_class("pc-update-notice");
        badge.set_visible(false);
        let sidebar_box = self.create_sidebar(&storage, &badge);
        if let Some(summary) = &summary {
            for ((item, label), index) in self.imp().optional_sizes.borrow().iter().zip([6, 7]) {
                label.set_text(&bytesize::ByteSize(summary.bytes[index]).to_string());
                if let Some((_, row)) = self
                    .imp()
                    .nav_rows
                    .borrow()
                    .iter()
                    .find(|(nav, _)| nav == item)
                {
                    row.set_visible(summary.bytes[index] > 0);
                }
            }
        }

        // === ÁREA DE CONTENIDO ===
        let content_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        content_box.set_hexpand(true);
        content_box.add_css_class("magnifico-content");
        content_box.add_css_class("magnifico-view");
        content_box.add_css_class("view");

        // Se conserva para actualizar el título de la página; no se muestra.
        let title = adw::WindowTitle::new(&crate::i18n::tr("Overview"), "");
        let report_button = gtk4::MenuButton::new();
        report_button.set_child(Some(&crate::ui::icon_image("ui/alert")));
        report_button.set_tooltip_text(Some(&crate::i18n::tr("Cleanup Result")));
        report_button.set_visible(false);
        report_button.add_css_class("flat");
        let report_popover = gtk4::Popover::new();
        let report_box = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        report_box.set_margin_top(12);
        report_box.set_margin_bottom(12);
        report_box.set_margin_start(12);
        report_box.set_margin_end(12);
        let report_label = gtk4::Label::new(None);
        report_label.set_wrap(true);
        report_label.set_xalign(0.0);
        report_label.set_max_width_chars(48);
        report_label.set_selectable(true);
        report_box.append(&report_label);
        let explanation = gtk4::Label::new(Some(&crate::i18n::tr(
            "Look again after installing or building something, or after changing your rules.",
        )));
        explanation.set_wrap(true);
        explanation.set_xalign(0.0);
        explanation.set_max_width_chars(48);
        explanation.add_css_class("dim-label");
        report_box.append(&explanation);
        report_popover.set_child(Some(&report_box));
        let window = self.downgrade();
        report_popover.connect_show(move |_| {
            if let Some(window) = window.upgrade() {
                if let Some(button) = window.imp().report_button.borrow().as_ref() {
                    button.remove_css_class("accent");
                }
            }
        });
        report_button.set_popover(Some(&report_popover));
        // Sin cabecera de contenido: el resultado de limpieza va en la cabecera de la
        // barra lateral.
        if let Some(top) = sidebar_box
            .first_child()
            .and_downcast::<gtk4::WindowHandle>()
            .and_then(|handle| handle.child())
            .and_downcast::<gtk4::Box>()
        {
            report_button.set_valign(gtk4::Align::Center);
            top.append(&report_button);
        }
        self.imp().report_button.replace(Some(report_button));
        self.imp().report_label.replace(Some(report_label));

        // Pila de contenido
        let content_stack = gtk4::Stack::new();
        content_stack.set_hhomogeneous(false);
        content_stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
        content_stack.set_transition_duration(theme::transition_duration(self, 200));
        content_stack.set_hexpand(true);
        // La cabecera y el contenido comparten el mismo tinte uniforme, incluso al
        // cambiar el alto de la ventana o mostrar la bandeja de selección.
        let surface = content_box.downgrade();
        let previous = RefCell::new(None::<String>);
        content_stack.connect_visible_child_name_notify(move |stack| {
            let Some(surface) = surface.upgrade() else {
                return;
            };
            if let Some(class) = previous.take() {
                surface.remove_css_class(&class);
            }
            if let Some(name) = stack.visible_child_name() {
                let class = format!("page-{name}");
                surface.add_css_class(&class);
                previous.replace(Some(class));
            }
        });

        // Crear las páginas
        let dashboard_page = DashboardPage::new(storage.clone());
        let cleanup_log_page = CleanupLogPage::new();
        let review_store = self
            .imp()
            .review_store
            .borrow_mut()
            .get_or_insert_with(super::review_scan_store::ReviewScanStore::new)
            .clone();
        review_store.set_summary_present(summary.is_some());
        let applications_page = super::uninstaller_page::UninstallerPage::new(review_store.clone());
        self.imp()
            .uninstaller_page
            .replace(Some(applications_page.clone()));
        let storage_analyzer_page = StorageAnalyzerPage::new();
        let settings_page = SettingsPage::new(
            storage.clone(),
            crate::updater::group(self, storage.clone(), badge.clone(), version),
        );
        let weak = self.downgrade();
        let page = settings_page.downgrade();
        badge.connect_clicked(move |_| {
            if let (Some(window), Some(page)) = (weak.upgrade(), page.upgrade()) {
                window.navigate_to_settings();
                page.show_updates();
            }
        });
        let clean_store = self
            .imp()
            .clean_store
            .borrow_mut()
            .get_or_insert_with(|| super::clean_scan_store::CleanScanStore::new(storage.clone()))
            .clone();
        clean_store.set_summary_present(summary.is_some());
        for (kind, name) in [
            (
                crate::services::clean_sources::CleanPageKind::AppCaches,
                "browsers",
            ),
            (
                crate::services::clean_sources::CleanPageKind::DevTools,
                "dev-tools",
            ),
            (
                crate::services::clean_sources::CleanPageKind::System,
                "system-cleanup",
            ),
        ] {
            let page = super::clean_list_page::CleanListPage::new(
                kind,
                storage.clone(),
                clean_store.clone(),
            );
            content_stack.add_named(page.widget(), Some(name));
            self.imp().clean_pages.borrow_mut().push(page);
        }

        // Añadir las páginas a la pila
        // El planificador por reglas y la limpieza segura comparten este controlador.
        // Su vista heredada queda fuera de la navegación; las confirmaciones
        // corresponden a la ventana.
        dashboard_page.set_visible(false);
        main_box.append(&dashboard_page);
        let weak = self.downgrade();
        let flights = super::flight_layer::FlightLayer::new();
        let overview = super::overview_page::OverviewPage::new(
            storage.clone(),
            clean_store.clone(),
            review_store.clone(),
            self.imp().summary.borrow().clone(),
            move |sizes, trash| {
                if let Some(window) = weak.upgrade() {
                    let labels = window.imp().sidebar_sizes.borrow();
                    for (label, index) in labels.iter().zip([0, 1, 2, 3, 4]) {
                        let bytes = sizes[index];
                        label.set_text(&bytesize::ByteSize(bytes).to_string());
                    }
                    if let Some(label) = window.imp().trash_label.borrow().as_ref() {
                        let size = bytesize::ByteSize(trash).to_string();
                        if crate::services::simulation::active() && label.text().as_str() == size {
                            // El recuento puede cambiar aunque el tamaño redondeado sea idéntico.
                            label.notify("label");
                        } else {
                            label.set_text(&size);
                        }
                    }
                }
            },
            flights.clone(),
            first_build,
        );
        // Las celdas limpiadas vuelan hacia el botón de papelera de la barra lateral.
        if let Some(trash) = self
            .imp()
            .trash_label
            .borrow()
            .as_ref()
            .and_then(|label| label.ancestor(gtk4::MenuButton::static_type()))
        {
            overview.set_trash_target(&trash);
        }
        content_stack.add_named(&overview.widget, Some(NavItem::Dashboard.stack_name()));
        content_stack.set_visible_child_name(NavItem::Dashboard.stack_name());
        self.imp().overview_page.replace(Some(overview));
        // Esta página está deliberadamente ausente de NavItem::all(), para poder
        // abrirla tras una limpieza sin que aparezca en la barra lateral.
        let about = super::about_page::AboutPage::new();
        content_stack.add_named(&about.widget, Some("about"));
        self.imp().about_page.replace(Some(about));

        content_stack.add_named(
            applications_page.widget(),
            Some(NavItem::Applications.stack_name()),
        );
        content_stack.add_named(
            &storage_analyzer_page,
            Some(NavItem::StorageAnalyzer.stack_name()),
        );
        // Modelos de IA y Juegos: sus filas de la barra lateral solo aparecen cuando se
        // encuentra algo.
        for spec in [
            &super::review_items_page::MODELS,
            &super::review_items_page::GAMES,
        ] {
            let page = super::review_items_page::ReviewItemsPage::new(review_store.clone(), spec);
            let name = match spec.kind {
                super::review_scan_store::Kind::Models => NavItem::AiModels.stack_name(),
                _ => NavItem::Games.stack_name(),
            };
            content_stack.add_named(page.widget(), Some(name));
            self.imp().review_item_pages.borrow_mut().push(page);
        }
        let weak = self.downgrade();
        let watched = review_store.clone();
        review_store.subscribe(move || {
            if let Some(window) = weak.upgrade() {
                window.sync_optional_rows(&watched);
                window.sync_sidebar_spinners();
            }
        });
        let weak = self.downgrade();
        clean_store.subscribe(move |_| {
            if let Some(window) = weak.upgrade() {
                window.sync_sidebar_spinners();
            }
        });
        self.sync_optional_rows(&review_store);
        self.sync_sidebar_spinners();
        let large_files_page = super::large_files_page::LargeFilesPage::new(review_store);
        self.imp()
            .large_files_page
            .replace(Some(large_files_page.clone()));
        content_stack.add_named(
            large_files_page.widget(),
            Some(NavItem::LargeFiles.stack_name()),
        );
        content_stack.add_named(&settings_page, Some(NavItem::Settings.stack_name()));
        // Cada página de categoría muestra el mapa del disco con sus propias celdas en color.
        if let Some(overview) = self.imp().overview_page.borrow().as_ref() {
            for (name, category) in [
                (NavItem::Browsers, 0),
                (NavItem::UserSystem, 1),
                (NavItem::SystemCleanup, 2),
                (NavItem::LargeFiles, 3),
                (NavItem::Applications, 4),
                (NavItem::Applications, 5),
                (NavItem::AiModels, 6),
                (NavItem::Games, 7),
            ] {
                if let Some(page) = content_stack.child_by_name(name.stack_name()) {
                    overview.attach_strip(&page, category);
                }
            }
        }

        // Una franja fina sobre cada página: los botones de ventana al final, y el
        // resto la arrastra, como haría una cabecera.
        let controls = gtk4::WindowControls::new(gtk4::PackType::End);
        controls.set_decoration_layout(Some(&window_buttons_layout()));
        controls.set_halign(gtk4::Align::End);
        controls.set_hexpand(true);
        let drag = gtk4::WindowHandle::new();
        drag.add_css_class("pc-content-bar");
        if crate::services::simulation::active() {
            let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            let badge = gtk4::Label::new(Some("Simulación · Sin borrado real"));
            badge.add_css_class("heading");
            badge.add_css_class("warning");
            badge.set_margin_start(18);
            bar.append(&badge);
            let mode = gtk4::DropDown::from_strings(&["Normal", "Rápida", "Lenta", "Error"]);
            mode.set_selected(crate::services::simulation::profile());
            mode.connect_selected_notify(|mode| {
                crate::services::simulation::set_profile(mode.selected())
            });
            bar.append(&mode);
            let reset = gtk4::Button::with_label("Restablecer");
            let weak = self.downgrade();
            reset.connect_clicked(move |_| {
                let Some(window) = weak.upgrade() else {
                    return;
                };
                if window.operation_is_running() {
                    window.show_operation_running_dialog();
                    return;
                }
                crate::services::trash_store::reset_virtual();
                window.imp().clean_store.take();
                window.imp().review_store.take();
                window.setup_ui();
                window.sync_theme_preferences();
            });
            bar.append(&reset);
            bar.append(&controls);
            drag.set_child(Some(&bar));
        } else {
            drag.set_child(Some(&controls));
        }
        content_box.append(&drag);
        content_stack.set_vexpand(true);
        content_box.append(&content_stack);
        content_box.append(&self.selection_tray());

        // Ensamblar la distribución principal
        main_box.append(&sidebar_box);
        main_box.append(&content_box);

        // Guardar referencias
        self.imp().sidebar_box.replace(Some(sidebar_box));
        self.imp()
            .content_stack
            .replace(Some(content_stack.clone()));
        self.imp().dashboard_page.replace(Some(dashboard_page));
        self.imp().cleanup_log_page.replace(Some(cleanup_log_page));
        self.imp()
            .storage_analyzer_page
            .replace(Some(storage_analyzer_page));
        self.imp().content_title.replace(Some(title.clone()));

        // Gestionar la navegación
        let sidebar_list = self.imp().sidebar_list.borrow().clone();
        if let Some(list) = sidebar_list {
            let stack = content_stack.clone();
            let title_widget = title.clone();
            let window_weak = self.downgrade();
            list.connect_row_selected(move |_, row| {
                if let Some(row) = row {
                    let Some(window) = window_weak.upgrade() else {
                        return;
                    };
                    let nav_item = window
                        .imp()
                        .nav_rows
                        .borrow()
                        .iter()
                        .find(|(_, nav_row)| nav_row == row)
                        .map(|(item, _)| *item);
                    if let Some(nav_item) = nav_item {
                        stack.set_visible_child_name(nav_item.stack_name());
                        title_widget.set_title(&crate::i18n::tr(nav_item.title()));
                        title_widget.set_visible(false);

                        // Al volver al Panel, releer el almacenamiento para que el recuento
                        // de objetivos activados y el estado del botón de limpieza reflejen
                        // los cambios de reglas que el usuario haya hecho en otras páginas.
                        // Sin esto, el panel muestra datos obsoletos y el botón de limpieza
                        // puede quedar desactivado.
                        if nav_item == NavItem::Dashboard {
                            window.refresh_dashboard();
                        }
                    }
                }
            });
        }

        let shell = gtk4::Stack::new();
        shell.add_named(&main_box, Some("main"));
        // La capa de vuelo pinta sobre todo, barra lateral incluida.
        let overlay = gtk4::Overlay::new();
        overlay.set_child(Some(&shell));
        overlay.add_overlay(flights.widget());
        self.set_content(Some(&overlay));
        self.imp().shell.replace(Some(shell));
        crate::i18n::translate_widget_tree(&main_box);
    }

    /// Construye la navegación y los indicadores laterales para acceder a las secciones de la
    /// aplicación.
    fn create_sidebar(&self, _storage: &Arc<Storage>, badge: &gtk4::Button) -> gtk4::Box {
        use crate::i18n::tr;
        self.imp().sidebar_spinners.borrow_mut().clear();
        let sidebar = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        sidebar.set_width_request(Self::SIDEBAR_EXPANDED_WIDTH);
        sidebar.set_hexpand(false);
        sidebar.add_css_class("magnifico-sidebar");
        sidebar.add_css_class("pc-sidebar");
        // Fila superior: logo y nombre (los botones de ventana viven sobre la página) y
        // el botón de resultado de limpieza al final. Arrastrarla mueve la ventana.
        let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        top.add_css_class("pc-sidebar-top");
        let header = gtk4::WindowHandle::new();
        header.set_child(Some(&top));
        sidebar.append(&header);
        let brand = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        brand.add_css_class("pc-brand");
        let logo = gtk4::Image::from_icon_name(crate::APP_ID);
        logo.set_pixel_size(22);
        brand.append(&logo);
        let name = gtk4::Label::new(Some(crate::APP_NAME));
        name.add_css_class("pc-row-title");
        brand.append(&name);
        // Pulsar el logo o el nombre vuelve a la vista general.
        brand.set_cursor_from_name(Some("pointer"));
        let home = gtk4::GestureClick::new();
        let weak = self.downgrade();
        home.connect_released(move |_, _, _, _| {
            if let Some(window) = weak.upgrade() {
                window.navigate_to_page("dashboard");
            }
        });
        brand.add_controller(home);
        brand.set_hexpand(true);
        brand.set_halign(gtk4::Align::Start);
        top.append(&brand);
        // Arriba a la derecha: qué disco se analiza.
        let weak = self.downgrade();
        top.append(&super::disk_menu::button(move |source| {
            if let Some(window) = weak.upgrade() {
                window.select_analysis_disk(source);
            }
        }));
        let list = gtk4::ListBox::new();
        list.add_css_class("navigation-sidebar");
        list.set_selection_mode(gtk4::SelectionMode::Single);
        let mut rows = Vec::new();
        let mut sizes = Vec::new();
        let mut optional = Vec::new();
        for item in NavItem::all() {
            let row = gtk4::ListBoxRow::new();
            row.set_widget_name(item.stack_name());
            let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            content.add_css_class("pc-nav-row");
            content.append(&gtk4::Image::from_icon_name(item.icon_name()));
            let short = match item {
                NavItem::Browsers => "App caches",
                NavItem::UserSystem => "Development",
                NavItem::Applications => "Uninstall apps",
                _ => item.title(),
            };
            let label = gtk4::Label::new(Some(&tr(short)));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            label.set_max_width_chars(1);
            label.set_tooltip_text(Some(&tr(item.title())));
            content.append(&label);
            if *item != NavItem::Dashboard {
                let size = gtk4::Label::new(Some(&tr("…")));
                size.add_css_class("pc-tertiary");
                size.set_ellipsize(gtk4::pango::EllipsizeMode::None);
                size.set_hexpand(false);
                let cached_index = match item {
                    NavItem::Browsers => 0,
                    NavItem::UserSystem => 1,
                    NavItem::SystemCleanup => 2,
                    NavItem::LargeFiles => 3,
                    NavItem::Applications => 4,
                    NavItem::AiModels => 6,
                    _ => 7,
                };
                if *item == NavItem::StorageAnalyzer {
                    size.set_text("");
                } else if let Some(summary) = self.imp().summary.borrow().as_ref() {
                    size.set_text(&bytesize::ByteSize(summary.bytes[cached_index]).to_string());
                }
                size.set_visible(false);
                content.append(&size);
                let spinner = super::cleanup_fx::Spinner::new(12);
                spinner.widget().set_tooltip_text(Some(&tr("Refreshing…")));
                spinner.set_spinning(false);
                let space = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
                space.set_size_request(12, 12);
                space.set_valign(gtk4::Align::Center);
                space.append(spinner.widget());
                content.append(&space);
                self.imp()
                    .sidebar_spinners
                    .borrow_mut()
                    .push((*item, spinner));
                if matches!(item, NavItem::AiModels | NavItem::Games) {
                    row.set_visible(
                        self.imp()
                            .summary
                            .borrow()
                            .as_ref()
                            .is_some_and(|s| s.bytes[cached_index] > 0),
                    );
                    optional.push((*item, size));
                } else if *item != NavItem::StorageAnalyzer {
                    sizes.push(size);
                }
            }
            row.set_child(Some(&content));
            list.append(&row);
            rows.push((*item, row));
        }
        list.set_header_func(|row, _| {
            let section = match row.widget_name().as_str() {
                "browsers" => Some("CLEAN"),
                "large-files" => Some("REVIEW"),
                _ => None,
            };
            if let Some(section) = section {
                let heading = gtk4::Label::new(Some(&crate::i18n::tr(section)));
                heading.set_xalign(0.0);
                heading.add_css_class("pc-sidebar-section");
                row.set_header(Some(&heading));
            } else {
                row.set_header(gtk4::Widget::NONE);
            }
        });
        list.select_row(Some(&rows[0].1));
        self.imp().nav_rows.replace(rows);
        self.imp().sidebar_sizes.replace(sizes);
        self.imp().optional_sizes.replace(optional);
        self.imp().sidebar_list.replace(Some(list.clone()));
        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        scroll.set_vexpand(true);
        scroll.set_child(Some(&list));
        sidebar.append(&scroll);
        sidebar.append(badge);
        for (icon, text, action) in [
            (
                "pc-preferences-system-symbolic",
                "Settings",
                "win.open-page",
            ),
            ("pc-help-about-symbolic", "About", "win.about"),
        ] {
            let button = gtk4::Button::new();
            button.add_css_class("pc-sidebar-bottom");
            let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
            content.append(&gtk4::Image::from_icon_name(icon));
            content.append(&gtk4::Label::new(Some(&tr(text))));
            button.set_child(Some(&content));
            button.set_action_name(Some(action));
            if text == "Settings" {
                button.set_action_target_value(Some(&"settings".to_variant()));
            }
            sidebar.append(&button);
        }
        let label = gtk4::Label::new(Some("…"));
        let trash = super::trash_popover::button(&label);
        sidebar.append(&trash);
        self.imp().trash_label.replace(Some(label));
        sidebar
    }

    /// Conecta las acciones de ventana y sus atajos para centralizar la navegación y la
    /// limpieza.
    fn setup_actions(&self) {
        // Acción de actualizar
        let refresh_action = gio::ActionEntry::builder("refresh")
            .activate(|window: &Self, _, _| {
                window.request_scan();
            })
            .build();

        let open_page = gio::SimpleAction::new("open-page", Some(glib::VariantTy::STRING));
        let weak = self.downgrade();
        open_page.connect_activate(move |_, target| {
            if let (Some(window), Some(name)) = (weak.upgrade(), target.and_then(|v| v.str())) {
                window.navigate_to_page(name);
            }
        });
        self.add_action(&open_page);

        let clean_action = gio::ActionEntry::builder("clean")
            .activate(|window: &Self, _, _| window.request_clean())
            .build();
        let review_action = gio::ActionEntry::builder("review-cleanup")
            .activate(|window: &Self, _, _| window.review_cleanup())
            .build();
        let about_action = gio::ActionEntry::builder("about")
            .activate(|window: &Self, _, _| {
                window.navigate_to_page("about");
            })
            .build();
        self.add_action_entries([refresh_action, clean_action, review_action, about_action]);
    }

    /// Observa los cambios del inventario de aplicaciones para mantener la navegación y las
    /// vistas sincronizadas.
    fn watch_deleted_apps(&self) {
        use std::{collections::HashSet, rc::Rc};
        let previous = Rc::new(RefCell::new(None::<HashSet<String>>));
        let generation = Rc::new(Cell::new(0u64));
        let weak = self.downgrade();
        let refresh: Rc<dyn Fn()> = Rc::new(move || {
            let Some(window) = weak.upgrade() else {
                return;
            };
            let Some(storage) = window.storage() else {
                return;
            };
            let current_generation = generation.get().wrapping_add(1);
            generation.set(current_generation);
            let (tx, rx) = async_channel::bounded(1);
            std::thread::spawn(move || {
                let current = gio::AppInfo::all()
                    .iter()
                    .filter_map(|a| a.id().map(|id| id.to_string()))
                    .collect::<HashSet<_>>();
                let enabled = storage.get_settings().review_deleted_apps;
                let _ = tx.send_blocking((current, enabled));
            });
            let weak = weak.clone();
            let previous = previous.clone();
            let generation = generation.clone();
            glib::spawn_future_local(async move {
                let Ok((current, enabled)) = rx.recv().await else {
                    return;
                };
                if generation.get() != current_generation {
                    return;
                }
                let removed = previous
                    .borrow()
                    .as_ref()
                    .is_some_and(|old| old.difference(&current).next().is_some());
                previous.replace(Some(current));
                let Some(window) = weak.upgrade() else {
                    return;
                };
                if !removed || window.operation_is_running() || !enabled {
                    return;
                }
                let dialog = super::dialogs::message_dialog(
                    Some(window.upcast_ref()),
                    &crate::i18n::tr("Deleted Apps"),
                    &crate::i18n::tr("An app was removed. Review the files it left behind."),
                );
                dialog.add_response("cancel", &crate::i18n::tr("Cancel"));
                dialog.add_response("review", &crate::i18n::tr("Review app leftovers"));
                let weak = window.downgrade();
                dialog.connect_response(None, move |_, response| {
                    if response == "review" {
                        if let Some(w) = weak.upgrade() {
                            w.navigate_to_page("applications-leftovers");
                        }
                    }
                });
                dialog.present();
            });
        });
        let monitor = gio::AppInfoMonitor::get();
        let changed = refresh.clone();
        monitor.connect_changed(move |_| changed());
        refresh();
        self.imp().app_monitor.replace(Some(monitor));
    }

    /// Muestra las secciones de juegos y modelos solo cuando sus análisis encuentran contenido.
    fn sync_optional_rows(&self, store: &super::review_scan_store::ReviewScanStore) {
        let rows = self.imp().nav_rows.borrow();
        for (item, label) in self.imp().optional_sizes.borrow().iter() {
            let kind = match item {
                NavItem::AiModels => super::review_scan_store::Kind::Models,
                _ => super::review_scan_store::Kind::Games,
            };
            let index = if *item == NavItem::AiModels { 6 } else { 7 };
            let bytes = store.items(kind).map(|i| i.bytes()).unwrap_or_else(|| {
                self.imp()
                    .summary
                    .borrow()
                    .as_ref()
                    .map_or(0, |s| s.bytes[index])
            });
            label.set_text(&bytesize::ByteSize(bytes).to_string());
            if let Some((_, row)) = rows.iter().find(|(i, _)| i == item) {
                row.set_visible(bytes > 0);
            }
        }
    }

    /// Sincroniza los indicadores laterales con los análisis pendientes para mostrar qué
    /// categorías siguen cargando.
    /// Cambia el disco que se analiza, lo guarda y vuelve a analizar todo con ese disco.
    pub(crate) fn select_analysis_disk(&self, source: Option<String>) {
        if let Some(storage) = self.storage() {
            let value = source.clone();
            if let Err(error) = storage.update_settings(|settings| settings.analysis_disk = value) {
                tracing::warn!("Failed to save the disk to analyze: {error}");
            }
        }
        crate::services::disk_scope::select(source.as_deref());
        if let Some(analyzer) = self.imp().storage_analyzer_page.borrow().as_ref() {
            analyzer.disk_changed();
        }
        if let Some(dashboard) = self.imp().dashboard_page.borrow().as_ref() {
            dashboard.refresh_disk_usage();
        }
        if let Some(overview) = self.imp().overview_page.borrow().as_ref() {
            overview.scan_everything();
        }
    }

    pub(crate) fn sync_sidebar_spinners(&self) {
        use super::review_scan_store::Kind;
        use crate::services::clean_sources::CleanPageKind;
        for (item, spinner) in self.imp().sidebar_spinners.borrow().iter() {
            let clean = match item {
                NavItem::Browsers => Some(CleanPageKind::AppCaches),
                NavItem::UserSystem => Some(CleanPageKind::DevTools),
                NavItem::SystemCleanup => Some(CleanPageKind::System),
                _ => None,
            };
            let review = match item {
                NavItem::LargeFiles => Some(Kind::LargeFiles),
                NavItem::Applications => Some(Kind::Apps),
                NavItem::AiModels => Some(Kind::Models),
                NavItem::Games => Some(Kind::Games),
                _ => None,
            };
            let loading = clean.is_some_and(|kind| {
                self.imp()
                    .clean_store
                    .borrow()
                    .as_ref()
                    .is_some_and(|s| s.loading(kind))
            }) || review.is_some_and(|kind| {
                self.imp()
                    .review_store
                    .borrow()
                    .as_ref()
                    .is_some_and(|s| s.loading(kind))
            });
            let loading = loading
                || (*item == NavItem::StorageAnalyzer
                    && self
                        .imp()
                        .storage_analyzer_page
                        .borrow()
                        .as_ref()
                        .is_some_and(|p| p.is_analyzing()));
            if spinner.is_spinning() != loading {
                spinner.set_spinning(loading);
            }
        }
    }

    /// Persiste el resumen actual para recuperar sus cifras al volver a abrir la aplicación.
    pub fn save_scan_summary(&self) {
        if let Some(overview) = self.imp().overview_page.borrow().as_ref() {
            overview.save_summary();
        }
    }

    pub(super) fn cleanup_surface(&self) -> Option<(gtk4::Overlay, super::overview_grid::Grid)> {
        let grid = self.imp().overview_page.borrow().as_ref()?.visible_grid()?;
        Some((self.content()?.downcast().ok()?, grid))
    }

    /// Marca el inicio de limpieza para coordinar la navegación y sus efectos visuales.
    pub fn begin_cleaning(&self) {
        self.imp().cleaning.set(true);
    }

    /// Finaliza el estado de limpieza y aplica las actualizaciones pendientes al volver a
    /// mostrar las páginas.
    pub fn finish_cleaning(&self) {
        self.imp().cleaning.set(false);
        if let Some(shell) = self.imp().shell.borrow().as_ref() {
            shell.set_visible_child_name("main");
            if let Some(child) = shell.child_by_name("cleaning") {
                shell.remove(&child);
            }
        }
        // Quedarse en la página en la que estaba el usuario; en cuanto vuelva a estar
        // en pantalla, el mapa de la propia categoría envía sus celdas a la papelera.
        if let Some(update) = self.imp().pending_overview.borrow_mut().take() {
            if let Some(overview) = self.imp().overview_page.borrow().as_ref() {
                overview.apply_removed(&update);
            }
        }
    }

    /// Actualiza el controlador de limpieza para reflejar el estado compartido de la ventana.
    pub fn refresh_dashboard(&self) {
        if let Some(dashboard) = self.imp().dashboard_page.borrow().as_ref() {
            dashboard.refresh();
        }
    }

    /// Distribuye las eliminaciones confirmadas a todos los inventarios y resúmenes sin iniciar
    /// nuevos análisis.
    pub async fn apply_removed(&self, update: crate::services::removal_update::RemovalUpdate) {
        let update = Arc::new(update);
        if let Some(overview) = self.imp().overview_page.borrow().as_ref() {
            overview.begin_removal();
        }
        let review = self.imp().review_store.borrow().clone();
        let clean = self.imp().clean_store.borrow().clone();
        if let Some(review) = review {
            review.set_summary_present(true);
            review.apply_removed(&update);
        }
        if let Some(clean) = clean {
            clean.set_summary_present(true);
            clean.apply_removed(update.clone()).await;
        }
        if let Some(analyzer) = self.imp().storage_analyzer_page.borrow().as_ref() {
            analyzer.apply_removed(&update);
        }
        if self.imp().cleaning.get() {
            let mut pending = self.imp().pending_overview.borrow_mut();
            match pending.as_mut() {
                Some(earlier) => earlier.merge((*update).clone()),
                None => *pending = Some((*update).clone()),
            }
        } else if let Some(overview) = self.imp().overview_page.borrow().as_ref() {
            overview.apply_removed(&update);
        }
        self.refresh_dashboard();
    }

    /// Actualiza el espacio y los indicadores tras vaciar la papelera para reflejar su
    /// contenido restante.
    pub fn apply_emptied_trash(&self, bytes: u64, remaining: u64) {
        if let Some(overview) = self.imp().overview_page.borrow().as_ref() {
            overview.empty_trash(bytes, remaining);
        }
    }

    /// Guarda los datos del resultado para presentar un informe de limpieza coherente.
    pub fn set_cleanup_log(
        &self,
        clean_result: &crate::models::CleanResult,
        scan_result: &crate::models::ScanResult,
        journal_result: Option<&Result<String, String>>,
        automatic: bool,
        system_journal_enabled: bool,
    ) {
        if let Some(page) = self.imp().cleanup_log_page.borrow().as_ref() {
            page.set_result(
                clean_result,
                scan_result,
                journal_result,
                automatic,
                system_journal_enabled,
            );
            if let Some(about) = self.imp().about_page.borrow().as_ref() {
                about.record(format!(
                    "{}\n{}",
                    chrono::Local::now().format("%x %X"),
                    page.text()
                ));
            }
        }
    }

    /// Registra el informe de limpieza para mantener su resultado disponible en la ventana.
    pub fn record_cleanup_report(&self, text: &str) {
        if let Some(about) = self.imp().about_page.borrow().as_ref() {
            about.record(format!(
                "{}\n{}",
                chrono::Local::now().format("%x %X"),
                text
            ));
        }
    }

    /// Añade una entrada al historial para conservar el contexto de las operaciones realizadas.
    pub fn append_cleanup_history(&self, text: &str) {
        if let Some(about) = self.imp().about_page.borrow().as_ref() {
            about.append_latest(text);
        }
    }

    /// Presenta el informe y su nivel de advertencia para comunicar el resultado de la
    /// operación.
    pub fn show_cleanup_report(&self, text: &str, warning: bool) {
        if let Some(label) = self.imp().report_label.borrow().as_ref() {
            label.set_text(text);
        }
        if let Some(button) = self.imp().report_button.borrow().as_ref() {
            button.set_visible(true);
            button.remove_css_class("warning");
            button.add_css_class(if warning { "warning" } else { "accent" });
        }
    }

    /// Explica el límite de seguridad alcanzado y ofrece abrir los ajustes; si hay una acción
    /// de autorización, permite omitir el límite una sola vez.
    pub fn show_blocked_dialog(&self, reason: &str, allow: Option<Box<dyn Fn()>>) {
        let tr = crate::i18n::tr;
        let dialog =
            super::dialogs::message_dialog(Some(self.upcast_ref()), &tr("Cleanup Blocked"), reason);
        dialog.add_response("close", &tr("Close"));
        if allow.is_some() {
            dialog.add_response("allow", &tr("Allow"));
            dialog.set_response_appearance("allow", adw::ResponseAppearance::Destructive);
        }
        dialog.add_response("settings", &tr("Open Settings"));
        dialog.set_response_appearance("settings", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("settings"));
        dialog.set_close_response("close");
        let weak = self.downgrade();
        dialog.connect_response(None, move |_, response| {
            if response == "settings" {
                if let Some(window) = weak.upgrade() {
                    window.navigate_to_page("settings");
                }
            } else if response == "allow" {
                if let Some(allow) = &allow {
                    allow();
                }
            }
        });
        dialog.present();
    }

    /// Selecciona una página por su nombre de pila para reproducir la navegación de la barra
    /// lateral.
    pub fn navigate_to_page(&self, stack_name: &str) {
        if stack_name == "applications" || stack_name == "applications-leftovers" {
            if let Some(page) = self.imp().uninstaller_page.borrow().as_ref() {
                page.show_leftovers(stack_name == "applications-leftovers");
            }
        }
        let stack_name = if stack_name == "applications-leftovers" {
            "applications"
        } else {
            stack_name
        };

        let row = self
            .imp()
            .nav_rows
            .borrow()
            .iter()
            .find(|(item, _)| item.stack_name() == stack_name)
            .map(|(_, row)| row.clone());
        if let (Some(sidebar), Some(row)) = (self.imp().sidebar_list.borrow().as_ref(), row) {
            sidebar.select_row(Some(&row));
        } else if let Some(stack) = self.imp().content_stack.borrow().as_ref() {
            if stack.child_by_name(stack_name).is_some() {
                stack.set_visible_child_name(stack_name);
                if let Some(sidebar) = self.imp().sidebar_list.borrow().as_ref() {
                    sidebar.unselect_all();
                }
            }
        }
    }

    /// Abre el controlador de limpieza para atender las acciones que requieren esa vista.
    pub fn navigate_to_dashboard(&self) {
        self.navigate_to_page(NavItem::Dashboard.stack_name());
    }

    /// Solicita actualizar las mediciones del resumen para atender el atajo de análisis de la
    /// ventana.
    pub fn request_scan(&self) {
        if self.imp().cleaning.get() {
            return;
        }
        self.navigate_to_dashboard();
        if let Some(overview) = self.imp().overview_page.borrow().as_ref() {
            overview.scan_everything();
        }
    }

    /// Agrupa las cachés en una sola revisión sin mezclar desinstalaciones ni
    /// archivos personales con los objetivos del limpiador.
    fn review_selected_cleanup(&self) {
        if self.operation_is_running() {
            self.show_operation_running_dialog();
            return;
        }
        let Some(store) = self.imp().clean_store.borrow().clone() else {
            return;
        };
        if store.busy() {
            self.show_operation_running_dialog();
            return;
        }
        let Some(storage) = self.storage() else {
            return;
        };
        let items = self
            .imp()
            .clean_pages
            .borrow()
            .iter()
            .enumerate()
            .filter(|(index, _)| super::selection_bus::state(*index).0 > 0)
            .flat_map(|(_, page)| page.selection())
            .collect();
        self.imp().reviewing.set(true);
        let window = self.clone();
        super::clean_workflow::confirm(self, storage, store, items, move || {
            window.imp().reviewing.set(false)
        });
    }

    /// Mantiene una bandeja accesible al navegar. Cada grupo conserva su diálogo
    /// de confirmación y su política de eliminación.
    fn selection_tray(&self) -> gtk4::Box {
        use super::selection_bus as bus;
        use crate::i18n::tr;
        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        bar.add_css_class("pc-selection-tray");
        let summary = gtk4::Label::new(None);
        summary.set_hexpand(true);
        summary.set_xalign(0.0);
        summary.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        bar.append(&summary);
        let clear = gtk4::Button::with_label(&tr("Deselect all"));
        clear.add_css_class("flat");
        let weak = self.downgrade();
        clear.connect_clicked(move |_| {
            if let Some(window) = weak.upgrade() {
                if window.operation_is_running() {
                    return;
                }
                let imp = window.imp();
                for page in imp.clean_pages.borrow().iter() {
                    page.clear_selection();
                }
                for page in imp.review_item_pages.borrow().iter() {
                    page.clear_selection();
                }
                if let Some(page) = imp.large_files_page.borrow().as_ref() {
                    page.clear_selection();
                }
                if let Some(page) = imp.uninstaller_page.borrow().as_ref() {
                    page.clear_selection();
                }
            }
        });
        bar.append(&clear);
        let menu = gtk4::MenuButton::new();
        menu.set_label(&tr("Review selection"));
        menu.set_direction(gtk4::ArrowType::Up);
        let popover = gtk4::Popover::new();
        let list = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        popover.set_child(Some(&list));
        menu.set_popover(Some(&popover));
        bar.append(&menu);
        let weak = self.downgrade();
        popover.connect_show(move |popover| {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            for (id, item) in SECTIONS.iter().enumerate() {
                let bytes = bus::state(id).0;
                if bytes == 0 {
                    continue;
                }
                let title = if id == 5 { "Leftovers" } else { item.title() };
                let button = gtk4::Button::with_label(&format!(
                    "{} · {}",
                    tr(title),
                    super::review_widgets::size(bytes)
                ));
                let weak = weak.clone();
                let pop = popover.downgrade();
                button.connect_clicked(move |_| {
                    if let Some(pop) = pop.upgrade() {
                        pop.popdown();
                    }
                    if let Some(window) = weak.upgrade() {
                        if window.operation_is_running() {
                            window.show_operation_running_dialog();
                            return;
                        }
                        window.navigate_to_page(if id == 5 {
                            "applications-leftovers"
                        } else {
                            item.stack_name()
                        });
                    }
                });
                list.append(&button);
            }
            if (0..3).any(|i| bus::state(i).0 > 0) {
                let button = gtk4::Button::with_label(&tr("Review cleanup"));
                button.add_css_class("suggested-action");
                let weak = weak.clone();
                let pop = popover.downgrade();
                button.connect_clicked(move |_| {
                    if let Some(pop) = pop.upgrade() {
                        pop.popdown();
                    }
                    if let Some(window) = weak.upgrade() {
                        window.review_selected_cleanup();
                    }
                });
                list.append(&button);
            }
        });
        const SECTIONS: [NavItem; 8] = [
            NavItem::Browsers,
            NavItem::UserSystem,
            NavItem::SystemCleanup,
            NavItem::LargeFiles,
            NavItem::Applications,
            NavItem::Applications,
            NavItem::AiModels,
            NavItem::Games,
        ];
        let weak = bar.downgrade();
        let refresh = move |_: usize| {
            let Some(bar) = weak.upgrade() else {
                return;
            };
            let active: Vec<_> = (0..8).filter(|&i| bus::state(i).0 > 0).collect();
            bar.set_visible(!active.is_empty());
            // No sumar categorías que pueden contener el mismo archivo.
            if let [i] = active.as_slice() {
                summary.set_text(&format!(
                    "{} · {}",
                    tr(if *i == 5 {
                        "Leftovers"
                    } else {
                        SECTIONS[*i].title()
                    }),
                    super::review_widgets::size(bus::state(*i).0)
                ));
            } else {
                summary.set_text(&crate::i18n::tr_args(
                    "{count} sections selected",
                    &[("{count}", &active.len().to_string())],
                ));
            }
        };
        refresh(0);
        bus::subscribe(refresh);
        bar
    }

    /// La acción mantiene el estado del botón aunque el mapa reconstruya la cabecera.
    pub(super) fn set_preparing_cleanup(&self, preparing: bool) {
        if let Some(action) = self
            .lookup_action("review-cleanup")
            .and_downcast::<gio::SimpleAction>()
        {
            action.set_enabled(!preparing);
        }
    }

    /// Abre la revisión de objetivos para que el usuario decida qué se limpiará.
    fn review_cleanup(&self) {
        if self.operation_is_running() || self.imp().reviewing.get() {
            return;
        }
        let Some(store) = self.imp().clean_store.borrow().clone() else {
            return;
        };
        let Some(storage) = self.storage() else {
            return;
        };
        self.imp().reviewing.set(true);
        self.set_preparing_cleanup(true);
        store.request_all(false);
        let window = self.clone();
        glib::spawn_future_local(async move {
            store.wait_ready().await;
            let items = super::clean_workflow::safe_items(&store);
            super::clean_workflow::confirm(&window.clone(), storage, store, items, move || {
                window.imp().reviewing.set(false);
            });
        });
    }

    /// Despacha la limpieza al controlador adecuado para usar la selección y las comprobaciones
    /// vigentes.
    pub fn request_clean(&self) {
        if self.operation_is_running() {
            self.show_operation_running_dialog();
            return;
        }
        self.navigate_to_dashboard();
        if let Some(dashboard) = self.imp().dashboard_page.borrow().as_ref() {
            dashboard.request_clean();
        }
    }

    /// Intenta ejecutar una limpieza programada mediante el controlador y comunica si pudo
    /// iniciarse.
    pub fn request_scheduled_clean(&self) -> bool {
        if crate::services::simulation::active() {
            return false;
        }
        if self.operation_is_running() {
            return false;
        }
        self.imp()
            .dashboard_page
            .borrow()
            .as_ref()
            .map(DashboardPage::request_scheduled_clean)
            .unwrap_or(false)
    }

    /// Consulta si hay una operación activa para impedir que se solapen tareas incompatibles.
    pub fn operation_is_running(&self) -> bool {
        self.imp().updating.get()
            || self.imp().cleaning.get()
            || self.imp().reviewing.get()
            || self.dashboard_operation_is_running()
            || self.storage_analyzer_operation_is_running()
            || self.system_operation_is_running()
    }

    /// Consulta el controlador de limpieza para impedir operaciones concurrentes desde otras
    /// páginas.
    pub fn dashboard_operation_is_running(&self) -> bool {
        self.imp()
            .dashboard_page
            .borrow()
            .as_ref()
            .map(DashboardPage::operation_is_running)
            .unwrap_or(false)
    }

    /// Consulta el analizador de almacenamiento para evitar acciones incompatibles durante su
    /// trabajo.
    pub fn storage_analyzer_operation_is_running(&self) -> bool {
        self.imp()
            .storage_analyzer_page
            .borrow()
            .as_ref()
            .map(StorageAnalyzerPage::operation_is_running)
            .unwrap_or(false)
    }

    /// Consulta las operaciones del sistema para coordinar su exclusión con el resto de tareas.
    pub fn system_operation_is_running(&self) -> bool {
        self.imp()
            .clean_pages
            .borrow()
            .iter()
            .any(|p| p.operation_is_running())
    }

    /// Informa de la operación en curso para explicar por qué no puede iniciarse otra.
    pub fn show_operation_running_dialog(&self) {
        if self.imp().cleaning.get() {
            let dialog = super::dialogs::message_dialog(
                Some(self.upcast_ref()),
                &crate::i18n::tr("Operation in Progress"),
                &crate::i18n::tr("Wait for the current cleanup to finish."),
            );
            dialog.add_response("close", &crate::i18n::tr("Close"));
            dialog.present();
            return;
        }
        if let Some(analyzer) = self.imp().storage_analyzer_page.borrow().as_ref() {
            if analyzer.operation_is_running() {
                analyzer.show_operation_running_dialog();
                return;
            }
        }
        if let Some(dashboard) = self.imp().dashboard_page.borrow().as_ref() {
            dashboard.show_operation_running_dialog();
        }
    }

    /// Abre las preferencias para permitir corregir las opciones relacionadas con una
    /// operación.
    pub fn navigate_to_settings(&self) {
        self.navigate_to_page(NavItem::Settings.stack_name());
    }

    /// Devuelve el almacenamiento de la ventana para compartir preferencias y reglas entre
    /// páginas.
    pub fn storage(&self) -> Option<Arc<Storage>> {
        self.imp().storage.borrow().as_ref().cloned()
    }

    /// Aplica las preferencias de apariencia a la ventana para reflejar los cambios sin
    /// reiniciar.
    pub fn sync_theme_preferences(&self) {
        theme::sync_runtime_classes(self);

        if let Some(stack) = self.imp().content_stack.borrow().as_ref() {
            stack.set_transition_duration(theme::transition_duration(self, 200));
        }
    }

    /// Reconstruye las páginas desde sus textos originales para cambiar de idioma sin traducir
    /// sobre una traducción anterior.
    pub fn reload_translations(&self) {
        if self.operation_is_running() {
            self.show_operation_running_dialog();
            return;
        }
        self.setup_ui();
        self.sync_theme_preferences();
    }
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    /// Verifica que las páginas en español mantienen el ancho mínimo de ventana por debajo de
    /// mil píxeles.
    #[test]
    #[ignore = "Requires a GTK display; run with GDK_BACKEND=x11 and --ignored"]
    fn spanish_pages_keep_window_minimum_under_1000() {
        // Un subproceso aísla la configuración regional, GTK y el almacenamiento de las
        // pruebas en paralelo.
        if std::env::var_os("MAGNIFICO_LAYOUT_FIXTURE").is_none() {
            let home = tempfile::tempdir().unwrap();
            let out = std::process::Command::new(std::env::current_exe().unwrap())
                .env("MAGNIFICO_LAYOUT_FIXTURE", "1")
                .env("HOME", home.path())
                .env("XDG_CONFIG_HOME", home.path().join(".config"))
                .env("XDG_CACHE_HOME", home.path().join(".cache"))
                .env("XDG_DATA_HOME", home.path().join(".local/share"))
                .env("XDG_DATA_DIRS", home.path().join("empty"))
                .args([
                    "--exact",
                    "ui::main_window::layout_tests::spanish_pages_keep_window_minimum_under_1000",
                    "--ignored",
                    "--nocapture",
                ])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return;
        }
        gtk4::init().expect("GTK measurement requires a display connection");
        adw::init().unwrap();
        let display =
            gtk4::gdk::Display::default().expect("GTK measurement requires a display connection");
        crate::fonts::register();
        crate::i18n::set_language(crate::models::AppLanguage::Spanish);
        let css = gtk4::CssProvider::new();
        css.load_from_data(include_str!("../../data/style.css"));
        gtk4::style_context_add_provider_for_display(
            &display,
            &css,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        let window: MainWindow = glib::Object::builder()
            .property("default-width", 1000)
            .property("default-height", 830)
            .build();
        window.imp().storage.replace(Some(Arc::new(Storage::new())));
        window.setup_ui();
        window.add_css_class("magnifico-light");
        for label in window.imp().sidebar_sizes.borrow().iter() {
            label.set_text("128.1 GB");
        }
        window.present();
        let context = glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
        let sidebar = window.imp().sidebar_box.borrow().as_ref().unwrap().clone();
        for dark in [false, true] {
            let style = adw::StyleManager::default();
            style.set_color_scheme(if dark {
                adw::ColorScheme::ForceDark
            } else {
                adw::ColorScheme::ForceLight
            });
            window.sync_theme_preferences();
            let trash = window.imp().trash_label.borrow().as_ref().unwrap().clone();
            for text in [
                crate::i18n::tr("Trash…"),
                crate::i18n::tr("Measuring Trash…"),
                crate::i18n::tr_args("{size} in Trash", &[("{size}", "128.1 GB")]),
            ] {
                trash.set_text(&text);
                let (minimum, natural, _, _) = sidebar.measure(gtk4::Orientation::Horizontal, -1);
                assert_eq!(minimum, 260, "{text}: sidebar minimum");
                assert_eq!(natural, 260, "{text}: sidebar natural");
            }
            for name in [
                "dashboard",
                "browsers",
                "dev-tools",
                "system-cleanup",
                "large-files",
                "applications",
                "settings",
                "about",
            ] {
                window.navigate_to_page(name);
                let stack = window
                    .imp()
                    .content_stack
                    .borrow()
                    .as_ref()
                    .unwrap()
                    .clone();
                let page = stack.visible_child().unwrap();
                let (page_min, _, _, _) = page.measure(gtk4::Orientation::Horizontal, -1);
                let (window_min, _, _, _) = window.measure(gtk4::Orientation::Horizontal, -1);
                println!("{name}: page minimum={page_min}, window minimum={window_min}");
                assert!(page_min <= 760, "{name}: content minimum {page_min}");
                assert!(window_min <= 1000, "{name}: window minimum {window_min}");
            }
        }
        window.close();
    }
}

/// Reordena los botones del sistema al inicio de la barra lateral y conserva el cierre en el
/// borde exterior.
fn window_buttons_layout() -> String {
    let layout = gtk4::Settings::default()
        .and_then(|s| s.gtk_decoration_layout())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "menu:minimize,maximize,close".into());
    decoration_layout_at_end(&layout)
}

/// Lleva los botones de ventana al extremo final y refleja los del inicio para mantener el
/// cierre en el borde exterior.
fn decoration_layout_at_end(layout: &str) -> String {
    let (start, end) = layout.split_once(':').unwrap_or((layout, ""));
    let keep = |side: &str| {
        side.split(',')
            .map(str::trim)
            .filter(|b| matches!(*b, "close" | "minimize" | "maximize"))
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let mut buttons: Vec<_> = keep(start).into_iter().rev().collect();
    buttons.extend(keep(end));
    format!(":{}", buttons.join(","))
}

#[cfg(test)]
mod decoration_tests {
    /// Verifica que los botones de ventana se ordenan al extremo previsto sin incorporar menús.
    #[test]
    fn window_buttons_go_to_the_end_without_menus() {
        assert_eq!(
            super::decoration_layout_at_end("appmenu:minimize,maximize,close"),
            ":minimize,maximize,close"
        );
        assert_eq!(
            super::decoration_layout_at_end("close,minimize:icon"),
            ":minimize,close"
        );
        assert_eq!(super::decoration_layout_at_end("menu:close"), ":close");
    }
}
