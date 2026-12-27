use crate::storage::Storage;
use crate::theme;
use crate::ui::MainWindow;
use chrono::{Local, Utc};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, gio, glib};
use libadwaita as adw;
use libadwaita::subclass::prelude::*;
use std::cell::{Cell, RefCell};
use std::sync::Arc;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct MagnificoApplication {
        pub storage: RefCell<Option<Arc<Storage>>>,
        pub window: RefCell<Option<MainWindow>>,
        pub tray_cmd: RefCell<Option<async_channel::Sender<crate::tray::TrayCmd>>>,
        pub tray_hint_shown: Cell<bool>,
        pub tray_available: Cell<bool>,
        pub start_hidden: Cell<bool>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MagnificoApplication {
        const NAME: &'static str = "MagnificoApplication";
        type Type = super::MagnificoApplication;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for MagnificoApplication {
        /// Completa la inicialización del objeto GTK y conecta su interfaz después de
        /// construirlo.
        fn constructed(&self) {
            self.parent_constructed();

            let app = self.obj();
            app.set_application_id(Some(crate::APP_ID));
            app.set_resource_base_path(Some("/io/github/wfpaisa/Magnifico"));
            app.setup_actions();
        }
    }

    impl ApplicationImpl for MagnificoApplication {
        /// Presenta la ventana o respeta el inicio oculto para atender la activación de la
        /// aplicación.
        fn activate(&self) {
            let app = self.obj();
            let start_hidden = self.start_hidden.replace(false);

            if self.storage.borrow().is_none() {
                let storage = Arc::new(Storage::new());
                crate::i18n::set_language(storage.get_settings().language);
                theme::apply_color_scheme(
                    &adw::StyleManager::default(),
                    storage.get_settings().color_scheme,
                );
                *self.storage.borrow_mut() = Some(storage);
            }

            if let Some(window) = self.window.borrow().as_ref() {
                if !start_hidden {
                    window.present();
                }
                return;
            }

            let storage = self.storage.borrow().as_ref().unwrap().clone();
            let window = MainWindow::new(&app, storage.clone());
            window.set_hide_on_close(
                self.tray_available.get() && storage.get_settings().keep_in_tray,
            );

            let app_weak = app.downgrade();
            let size_storage = storage.clone();
            window.connect_close_request(move |window| {
                if window.operation_is_running() {
                    window.show_operation_running_dialog();
                    return glib::Propagation::Stop;
                }
                window.save_scan_summary();
                if let Err(error) = crate::services::scan_cache::flush() {
                    tracing::warn!("Could not flush scan summary: {error}");
                }
                if !window.is_maximized() && !window.is_fullscreen() {
                    let size = window.default_size();
                    if let Err(error) =
                        size_storage.update_settings(|settings| settings.window_size = Some(size))
                    {
                        tracing::warn!("Could not save the window size: {}", error);
                    }
                }
                if let Some(app) = app_weak.upgrade() {
                    if window.property::<bool>("hide-on-close") {
                        app.notify_tray_hint_once();
                    }
                }
                glib::Propagation::Proceed
            });

            app.load_css();

            *self.window.borrow_mut() = Some(window.clone());
            if !start_hidden {
                window.present();
            }
        }

        /// Inicializa los recursos y servicios comunes antes de abrir las ventanas de la
        /// aplicación.
        fn startup(&self) {
            self.parent_startup();
            crate::autostart::is_enabled();
            self.obj()
                .connect_window_added(|_, window| crate::ui::pointer_cursor::install(window));

            if self.storage.borrow().is_none() {
                let storage = Arc::new(Storage::new());
                crate::i18n::set_language(storage.get_settings().language);
                theme::apply_color_scheme(
                    &adw::StyleManager::default(),
                    storage.get_settings().color_scheme,
                );
                *self.storage.borrow_mut() = Some(storage);
            }

            if let Some(display) = gdk::Display::default() {
                let icon_theme = gtk4::IconTheme::for_display(&display);

                if let Ok(exe_path) = std::env::current_exe() {
                    if let Some(exe_dir) = exe_path.parent() {
                        let dev_icons = exe_dir.join("../../data/icons");
                        if dev_icons.exists() {
                            if let Some(path_str) = dev_icons
                                .canonicalize()
                                .ok()
                                .and_then(|p| p.to_str().map(String::from))
                            {
                                icon_theme.add_search_path(&path_str);
                            }
                        }
                    }
                }

                icon_theme.add_search_path("data/icons");
                // Iconos simbólicos de la pantalla de limpieza, integrados en el binario.
                icon_theme.add_resource_path("/io/github/wfpaisa/Magnifico/icons");
            }

            gtk4::Window::set_default_icon_name(crate::APP_ID);
            if !crate::services::simulation::active() {
                self.obj().setup_tray();
                self.obj().setup_in_app_scheduler();
            }
        }
    }

    impl GtkApplicationImpl for MagnificoApplication {}
    impl AdwApplicationImpl for MagnificoApplication {}
}

glib::wrapper! {
    pub struct MagnificoApplication(ObjectSubclass<imp::MagnificoApplication>)
        @extends gio::Application, gtk4::Application, adw::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl MagnificoApplication {
    /// Inicializa el estado y las dependencias de este componente para gestionar la aplicación
    /// GTK.
    pub fn new() -> Self {
        glib::Object::builder()
            .property("application-id", crate::APP_ID)
            .property(
                "flags",
                // La simulación de la vista general se abre junto a una copia instalada en ejecución.
                if crate::services::simulation::active() {
                    gio::ApplicationFlags::NON_UNIQUE
                } else {
                    gio::ApplicationFlags::FLAGS_NONE
                },
            )
            .build()
    }

    /// Registra si el arranque debe permanecer en segundo plano para respetar la opción de
    /// inicio.
    pub fn set_start_hidden(&self, start_hidden: bool) {
        self.imp().start_hidden.set(start_hidden);
    }

    /// Registra las acciones y atajos de la aplicación para conectar las órdenes del usuario.
    fn setup_actions(&self) {
        let quit_action = gio::ActionEntry::builder("quit")
            .activate(|app: &Self, _, _| {
                app.request_quit();
            })
            .build();

        let preferences_action = gio::ActionEntry::builder("preferences")
            .activate(|app: &Self, _, _| {
                app.show_preferences();
            })
            .build();

        let scan_action = gio::ActionEntry::builder("scan")
            .activate(|app: &Self, _, _| {
                if let Some(window) = app.imp().window.borrow().as_ref() {
                    window.present();
                    window.request_scan();
                }
            })
            .build();

        self.add_action_entries([scan_action, quit_action, preferences_action]);

        self.set_accels_for_action("app.quit", &["<Control>q"]);
        self.set_accels_for_action("app.scan", &["<Control><Shift>r"]);
        self.set_accels_for_action("window.close", &["<Control>w"]);
        self.set_accels_for_action("app.preferences", &["<Control>comma"]);
    }

    /// Prepara los iconos en el hilo GTK e inicia la bandeja para ofrecer acciones en segundo
    /// plano.
    fn setup_tray(&self) {
        // Se rasteriza aquí, en el hilo principal de GTK, porque pasa por
        // gdk-pixbuf. El hilo del tray solo recibe píxeles ya terminados.
        //
        // El color del glifo se fija al primer plano del panel en lugar del
        // esquema de colores de la aplicación — ver TRAY_FOREGROUND en tray.rs —,
        // así no hay nada que volver a renderizar cuando el escritorio cambia
        // entre claro y oscuro.
        let (cmd_tx, action_rx, status_rx) = crate::tray::start_tray_service(
            crate::tray::render_tray_icons(),
            crate::tray::render_menu_icons(),
        );
        *self.imp().tray_cmd.borrow_mut() = Some(cmd_tx.clone());

        let app_weak = self.downgrade();
        glib::spawn_future_local(async move {
            while let Ok(action) = action_rx.recv().await {
                let Some(app) = app_weak.upgrade() else {
                    break;
                };
                app.on_tray_action(action);
            }
        });

        let app_weak = self.downgrade();
        glib::spawn_future_local(async move {
            while let Ok(status) = status_rx.recv().await {
                let Some(app) = app_weak.upgrade() else {
                    break;
                };
                let available = matches!(status, crate::tray::TrayStatus::Available);
                app.imp().tray_available.set(available);
                let window = app.imp().window.borrow().as_ref().cloned();
                if let Some(window) = window {
                    window.set_hide_on_close(
                        available && app.storage().is_some_and(|s| s.get_settings().keep_in_tray),
                    );
                }
            }
        });

        self.sync_tray_preference();
    }

    /// Ajusta la bandeja a la preferencia guardada para aplicar sus cambios sin reiniciar.
    pub fn sync_tray_preference(&self) {
        let enabled = self.storage().is_none_or(|s| s.get_settings().keep_in_tray);
        if let Some(tx) = self.imp().tray_cmd.borrow().as_ref() {
            let _ = tx.try_send(if enabled {
                crate::tray::TrayCmd::Enable
            } else {
                crate::tray::TrayCmd::Disable
            });
        }
        if let Some(window) = self.imp().window.borrow().as_ref() {
            window.set_hide_on_close(enabled && self.imp().tray_available.get());
        }
    }

    /// Instala la comprobación periódica de horarios para ejecutar limpiezas mientras la
    /// aplicación está abierta.
    fn setup_in_app_scheduler(&self) {
        let app_weak = self.downgrade();
        glib::timeout_add_seconds_local(15, move || {
            let Some(app) = app_weak.upgrade() else {
                return glib::ControlFlow::Break;
            };

            app.run_scheduled_cleanup_if_due();
            glib::ControlFlow::Continue
        });
    }

    /// Comprueba los turnos pendientes e intenta una limpieza; conserva el reintento cuando la
    /// ventana está ocupada.
    fn run_scheduled_cleanup_if_due(&self) {
        let Some(storage) = self.storage() else {
            return;
        };
        let settings = storage.get_settings();
        if !settings.scheduled_cleanup_enabled {
            return;
        }

        // Las configuraciones guardadas antes de que existiera la puesta al día no
        // tienen línea base. Empieza a contar desde ahora para que actualizar nunca
        // dispare una ejecución inmediata.
        if settings.last_scheduled_cleanup.is_none() {
            if let Err(error) = storage.update_settings(|current| current.mark_schedule_changed()) {
                tracing::warn!("Could not save the cleanup schedule baseline: {error}");
            }
            return;
        }

        if !settings.scheduled_cleanup_due(&Local::now()) {
            return;
        }

        // Una ventana ocupada rechaza la solicitud; el siguiente ciclo lo reintenta.
        let started = self
            .imp()
            .window
            .borrow()
            .as_ref()
            .map(MainWindow::request_scheduled_clean)
            .unwrap_or(false);
        if started {
            tracing::info!("Starting scheduled cleanup");
            if let Err(error) = storage.update_settings(|current| {
                current.last_scheduled_cleanup = Some(Utc::now());
            }) {
                tracing::warn!("Could not record the scheduled cleanup time: {error}");
            }
        }
    }

    /// Despacha las acciones de la bandeja para abrir la ventana, limpiar o cerrar la
    /// aplicación.
    fn on_tray_action(&self, action: crate::tray::TrayAction) {
        match action {
            crate::tray::TrayAction::Open => self.present_main_window(),
            crate::tray::TrayAction::Clean => {
                self.present_main_window();
                if let Some(window) = self.imp().window.borrow().as_ref() {
                    window.request_clean();
                }
            }
            crate::tray::TrayAction::Close => self.request_quit(),
        }
    }

    /// Recupera o crea la ventana principal y la presenta para atender la solicitud de
    /// apertura.
    fn present_main_window(&self) {
        if let Some(window) = self.imp().window.borrow().as_ref() {
            window.present();
        } else {
            self.activate();
        }
    }

    /// Muestra una única explicación de la bandeja para que el usuario sepa que la aplicación
    /// sigue activa.
    fn notify_tray_hint_once(&self) {
        if self.imp().tray_hint_shown.replace(true) {
            return;
        }

        let notification = gio::Notification::new(crate::APP_NAME);
        notification.set_body(Some(
            "Magnífico is still running in the system tray. Use the tray menu's Close action to exit.",
        ));
        notification.set_icon(&gio::ThemedIcon::new(crate::APP_ID));
        self.send_notification(Some("tray-hint"), &notification);
    }

    /// Coordina el cierre de la aplicación con el estado de sus operaciones para evitar
    /// interrupciones indebidas.
    fn request_quit(&self) {
        if let Some(window) = self.imp().window.borrow().as_ref() {
            if window.operation_is_running() {
                window.present();
                window.show_operation_running_dialog();
                return;
            }
        }

        if let Some(window) = self.imp().window.borrow().as_ref() {
            window.save_scan_summary();
        }
        if let Err(error) = crate::services::scan_cache::flush() {
            tracing::warn!("Could not flush scan summary: {error}");
        }
        if let Some(sender) = self.imp().tray_cmd.borrow().as_ref() {
            let _ = sender.try_send(crate::tray::TrayCmd::Disable);
        }
        self.quit();
    }

    /// Carga los estilos de la aplicación para aplicar la apariencia de sus componentes.
    fn load_css(&self) {
        let provider = gtk4::CssProvider::new();
        Self::load_css_provider(&provider);

        let Some(display) = gtk4::gdk::Display::default() else {
            tracing::warn!("Could not get default display; skipping CSS provider registration");
            return;
        };
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
        crate::theme::install_blur_css(&display);

        self.refresh_theme_state();

        let style_manager = adw::StyleManager::default();
        let app_weak = self.downgrade();
        style_manager.connect_color_scheme_notify(move |_| {
            if let Some(app) = app_weak.upgrade() {
                app.refresh_theme_state();
                app.queue_redraw_all_windows();
            }
        });

        if style_manager.find_property("accent-color").is_some() {
            let app_weak = self.downgrade();
            style_manager.connect_notify_local(Some("accent-color"), move |_, _| {
                if let Some(app) = app_weak.upgrade() {
                    app.refresh_theme_state();
                    app.queue_redraw_all_windows();
                }
            });
        }

        let app_weak = self.downgrade();
        style_manager.connect_dark_notify(move |_| {
            if let Some(app) = app_weak.upgrade() {
                app.refresh_theme_state();
                app.queue_redraw_all_windows();
            }
        });

        let app_weak = self.downgrade();
        style_manager.connect_high_contrast_notify(move |_| {
            if let Some(app) = app_weak.upgrade() {
                app.refresh_theme_state();
                app.queue_redraw_all_windows();
            }
        });

        let Some(gtk_settings) = gtk4::Settings::default() else {
            tracing::warn!("Could not get GTK settings; skipping settings notifications");
            return;
        };

        let app_weak = self.downgrade();
        gtk_settings.connect_gtk_theme_name_notify(move |_| {
            if let Some(app) = app_weak.upgrade() {
                app.refresh_theme_state();
                app.queue_redraw_all_windows();
            }
        });

        let app_weak = self.downgrade();
        gtk_settings.connect_gtk_icon_theme_name_notify(move |_| {
            if let Some(app) = app_weak.upgrade() {
                app.refresh_theme_state();
                app.queue_redraw_all_windows();
            }
        });

        let app_weak = self.downgrade();
        gtk_settings.connect_gtk_application_prefer_dark_theme_notify(move |_| {
            if let Some(app) = app_weak.upgrade() {
                app.refresh_theme_state();
                app.queue_redraw_all_windows();
            }
        });

        let app_weak = self.downgrade();
        gtk_settings.connect_gtk_enable_animations_notify(move |_| {
            if let Some(app) = app_weak.upgrade() {
                app.refresh_theme_state();
                app.queue_redraw_all_windows();
            }
        });
    }

    /// Solicita el repintado de las ventanas para reflejar los cambios de apariencia.
    fn queue_redraw_all_windows(&self) {
        for widget in gtk4::Window::list_toplevels() {
            widget.queue_draw();
        }
    }

    /// Sincroniza las clases de tema de todas las ventanas, incluidos los diálogos
    /// transitorios.
    fn refresh_theme_state(&self) {
        theme::sync_light_palette();
        // `self.windows()` solo contiene las ventanas registradas en la
        // aplicación. Los diálogos de mensaje y otras ventanas transitorias no
        // se registran, pero también necesitan las clases en tiempo de ejecución
        // para mantener su superficie sincronizada con la ventana principal.
        for widget in gtk4::Window::list_toplevels() {
            let Ok(window) = widget.downcast::<gtk4::Window>() else {
                continue;
            };
            if let Ok(main_window) = window.clone().downcast::<MainWindow>() {
                main_window.sync_theme_preferences();
            } else if window.has_css_class("magnifico-dialog") {
                theme::sync_runtime_classes(&window);
            }
        }
    }

    /// Carga el proveedor de estilos para centralizar la aplicación del CSS.
    fn load_css_provider(provider: &gtk4::CssProvider) {
        if gio::resources_lookup_data(
            "/io/github/wfpaisa/Magnifico/style.css",
            gio::ResourceLookupFlags::NONE,
        )
        .is_ok()
        {
            provider.load_from_resource("/io/github/wfpaisa/Magnifico/style.css");
        } else {
            provider.load_from_data(include_str!("../data/style.css"));
        }
    }

    /// Abre la configuración para permitir modificar las preferencias de la aplicación.
    fn show_preferences(&self) {
        if let Some(window) = self.imp().window.borrow().as_ref() {
            window.navigate_to_settings();
        }
    }

    /// Devuelve el almacenamiento compartido para acceder a las preferencias y reglas
    /// persistidas.
    pub fn storage(&self) -> Option<Arc<Storage>> {
        self.imp().storage.borrow().as_ref().cloned()
    }
}

impl Default for MagnificoApplication {
    /// Construye los valores iniciales de este tipo para disponer de una configuración de
    /// referencia en la aplicación GTK.
    fn default() -> Self {
        Self::new()
    }
}
