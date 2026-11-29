use super::dialogs;
use crate::models::{CustomRule, DeletionMode};
use crate::services::SecurityAuditor;
use crate::storage::Storage;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct CustomPage {
        pub storage: RefCell<Option<Arc<Storage>>>,
        pub list_box: RefCell<Option<adw::PreferencesGroup>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CustomPage {
        const NAME: &'static str = "MagnificoCustomPage";
        type Type = super::CustomPage;
        type ParentType = gtk4::Box;
    }

    impl ObjectImpl for CustomPage {
        /// Completa la inicialización del objeto GTK y conecta su interfaz después de
        /// construirlo.
        fn constructed(&self) {
            self.parent_constructed();
        }
    }

    impl WidgetImpl for CustomPage {}
    impl BoxImpl for CustomPage {}
}

glib::wrapper! {
    pub struct CustomPage(ObjectSubclass<imp::CustomPage>)
        @extends gtk4::Widget, gtk4::Box;
}

impl CustomPage {
    /// Inicializa el estado y las dependencias de este componente para gestionar la gestión de
    /// reglas personalizadas.
    pub fn new(storage: Arc<Storage>) -> Self {
        let page: Self = glib::Object::builder()
            .property("orientation", gtk4::Orientation::Vertical)
            .property("spacing", 0)
            .build();

        page.imp().storage.replace(Some(storage));
        page.setup_ui();
        page
    }

    /// Construye los controles y conecta sus acciones para que la página pueda usarse.
    fn setup_ui(&self) {
        // Caja de contenido con márgenes - siguiendo la página de ajustes del gestor de red
        let content = gtk4::Box::builder()
            .orientation(gtk4::Orientation::Vertical)
            .spacing(24)
            .margin_top(0)
            .margin_bottom(0)
            .margin_start(0)
            .margin_end(0)
            .hexpand(true)
            .build();
        self.append(&content);

        // Cabecera
        let header = self.create_header();
        content.append(&header);

        // Botón de añadir
        let add_button = self.create_add_button();
        content.append(&add_button);

        // Lista de reglas
        let rules_group = self.create_rules_list();
        content.append(&rules_group);
    }

    /// Construye la cabecera de reglas personalizadas para identificar la sección y explicar su
    /// uso.
    fn create_header(&self) -> gtk4::Widget {
        let header_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);

        let title = gtk4::Label::new(Some("Custom Directories"));
        title.add_css_class("title-2");
        title.set_halign(gtk4::Align::Start);

        let description = gtk4::Label::new(Some(
            "Add your own directories to clean. Use with caution - these rules can delete important files if misconfigured.",
        ));
        description.add_css_class("dim-label");
        description.set_halign(gtk4::Align::Start);
        description.set_wrap(true);
        description.set_xalign(0.0);

        let warning = gtk4::Label::new(Some(
            "Advanced setting: verify every custom path before enabling cleanup.",
        ));
        warning.add_css_class("warning");
        warning.add_css_class("caption");
        warning.set_halign(gtk4::Align::Start);
        warning.set_wrap(true);
        warning.set_xalign(0.0);

        header_box.append(&title);
        header_box.append(&description);
        header_box.append(&warning);

        header_box.upcast()
    }

    /// Construye el botón de creación para iniciar el alta de una regla personalizada.
    fn create_add_button(&self) -> gtk4::Widget {
        let button_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        button_box.set_halign(gtk4::Align::Start);

        let add_button = gtk4::Button::new();
        let add_button_content = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        add_button_content.append(&gtk4::Image::from_icon_name("pc-list-add-symbolic"));
        add_button_content.append(&gtk4::Label::new(Some("Add Rule")));
        add_button.set_child(Some(&add_button_content));
        add_button.add_css_class("suggested-action");

        let page = self.downgrade();
        add_button.connect_clicked(move |_| {
            if let Some(page) = page.upgrade() {
                page.show_add_dialog();
            }
        });

        button_box.append(&add_button);
        button_box.upcast()
    }

    /// Construye la lista de reglas para permitir revisar y gestionar los objetivos del
    /// usuario.
    fn create_rules_list(&self) -> gtk4::Widget {
        let storage = self.imp().storage.borrow().as_ref().unwrap().clone();
        let rules = storage.get_custom_rules();

        let group = adw::PreferencesGroup::new();
        group.set_title("Custom Rules");
        group.set_description(Some("Your custom cleanup directories"));

        if rules.is_empty() {
            let row = adw::ActionRow::new();
            row.set_title("No custom rules");
            row.set_subtitle("Click 'Add Rule' to create one");
            row.add_css_class("dim-label");
            group.add(&row);
        } else {
            for rule in &rules {
                let row = self.create_rule_row(rule);
                group.add(&row);
            }
        }

        self.imp().list_box.replace(Some(group.clone()));
        group.upcast()
    }

    /// Presenta una regla con sus acciones para permitir modificar su participación o
    /// eliminarla.
    fn create_rule_row(&self, rule: &CustomRule) -> adw::ExpanderRow {
        let storage = self.imp().storage.borrow().as_ref().unwrap().clone();

        let expander = adw::ExpanderRow::new();
        // Los nombres y las rutas son texto de usuario, no marcado Pango ("Cache & Temp").
        expander.set_use_markup(false);
        expander.set_title(&rule.name);

        let search_name = rule
            .subfolder_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string);
        if let Some(search_name) = &search_name {
            expander.set_subtitle(&format!(
                "{} \u{2022} searching subfolders matching \"{}\"",
                rule.path.display(),
                search_name
            ));
        } else {
            expander.set_subtitle(&rule.path.display().to_string());
        }

        let enabled_row = adw::ActionRow::new();
        enabled_row.set_title("Enabled");

        let switch = gtk4::Switch::new();
        switch.set_active(rule.enabled);
        switch.set_valign(gtk4::Align::Center);

        let rule_id = rule.id;
        let storage_clone = storage.clone();
        switch.connect_active_notify(move |sw| {
            let enabled = sw.is_active();
            if let Err(e) = storage_clone.update_custom_rules(|rules| {
                if let Some(r) = rules.iter_mut().find(|r| r.id == rule_id) {
                    r.enabled = enabled;
                }
            }) {
                tracing::warn!("Failed to update custom rules: {}", e);
            }
        });

        let preview_storage = storage.clone();
        super::rule_preview::attach(
            &enabled_row,
            &switch,
            &rule.name,
            Arc::new(move |scanner| {
                let rules: Vec<CustomRule> = preview_storage
                    .get_custom_rules()
                    .into_iter()
                    .filter(|r| r.id == rule_id)
                    .map(|mut r| {
                        r.enabled = true;
                        r
                    })
                    .collect();
                scanner.scan_custom_rules(&rules)
            }),
        );
        enabled_row.add_suffix(&switch);
        enabled_row.set_activatable_widget(Some(&switch));
        expander.add_row(&enabled_row);

        let delete_row = adw::ActionRow::new();
        delete_row.set_title("Delete Rule");
        delete_row.set_subtitle("Remove this custom cleanup rule");

        let delete_button = gtk4::Button::from_icon_name("pc-user-trash-symbolic");
        delete_button.add_css_class("flat");
        delete_button.add_css_class("destructive-action");
        delete_button.set_valign(gtk4::Align::Center);
        delete_button.set_tooltip_text(Some("Delete this rule"));

        let page = self.downgrade();
        let rule_id_delete = rule.id;
        delete_button.connect_clicked(move |_| {
            if let Some(page) = page.upgrade() {
                page.delete_rule(rule_id_delete);
            }
        });

        delete_row.add_suffix(&delete_button);
        expander.add_row(&delete_row);

        // Filas de detalles
        let mode_row = adw::ActionRow::new();
        mode_row.set_title("Deletion Mode");
        mode_row.set_subtitle(rule.deletion_mode.description());
        expander.add_row(&mode_row);

        if let Some(search_name) = &search_name {
            let search_row = adw::ActionRow::new();
            search_row.set_title("Subfolder Search");
            let kind = if rule.cargo_only {
                "Rust (Cargo) build folders"
            } else {
                "folders"
            };
            search_row.set_subtitle(&format!(
                "Rescans \"{}\" for {} matching \"{}\" on every scan",
                rule.path.display(),
                kind,
                search_name
            ));
            expander.add_row(&search_row);
        }

        if let Some(pattern) = &rule.file_pattern {
            let pattern_row = adw::ActionRow::new();
            pattern_row.set_title("File Pattern");
            pattern_row.set_subtitle(pattern);
            expander.add_row(&pattern_row);
        }

        if rule.min_age_days > 0 {
            let age_row = adw::ActionRow::new();
            age_row.set_title("Minimum Age");
            age_row.set_subtitle(&format!("{} days", rule.min_age_days));
            expander.add_row(&age_row);
        }

        expander
    }

    /// Abre el formulario de creación para recoger la ruta y las opciones de la regla.
    fn show_add_dialog(&self) {
        let parent_window = self.root().and_then(|r| r.downcast::<gtk4::Window>().ok());
        // Un diálogo dentro de la ventana: un toplevel separado provocaba fallos de GTK en Wayland.
        let form_window = adw::Dialog::builder()
            .title(crate::i18n::tr("Add Custom Rule"))
            .content_width(580)
            .content_height(620)
            .build();
        form_window.add_css_class("magnifico-dialog");
        crate::theme::sync_runtime_classes(&form_window);

        let header = adw::HeaderBar::new();
        header.add_css_class("custom-rule-header");
        let title = adw::WindowTitle::new("Add Custom Rule", "");
        header.set_title_widget(Some(&title));

        let cancel_button = gtk4::Button::with_label("Cancel");
        let form_window_weak = form_window.downgrade();
        cancel_button.connect_clicked(move |_| {
            if let Some(form_window) = form_window_weak.upgrade() {
                form_window.close();
            }
        });

        let add_button = gtk4::Button::with_label("Add Rule");
        add_button.add_css_class("suggested-action");

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
        content.set_margin_top(18);
        content.set_margin_bottom(18);
        content.set_margin_start(18);
        content.set_margin_end(18);

        // Campo de nombre
        let name_group = adw::PreferencesGroup::new();
        let name_entry = adw::EntryRow::new();
        name_entry.set_title("Rule Name");
        name_group.add(&name_entry);
        content.append(&name_group);

        // Campo de ruta
        let path_group = adw::PreferencesGroup::new();
        let path_entry = adw::EntryRow::new();
        path_entry.set_title("Directory Path");
        path_entry.set_text("~/");

        let choose_path_button = gtk4::Button::from_icon_name("pc-folder-open-symbolic");
        choose_path_button.add_css_class("flat");
        choose_path_button.set_valign(gtk4::Align::Center);
        choose_path_button.set_tooltip_text(Some("Choose a directory"));
        path_entry.add_suffix(&choose_path_button);

        let picker_parent = parent_window.clone();
        let path_entry_for_picker = path_entry.clone();
        choose_path_button.connect_clicked(move |_| {
            let chooser = gtk4::FileChooserNative::new(
                Some("Choose a Directory"),
                picker_parent.as_ref(),
                gtk4::FileChooserAction::SelectFolder,
                Some("Select"),
                Some("Cancel"),
            );

            if let Some(current_path) =
                Self::expand_custom_path(path_entry_for_picker.text().as_str())
            {
                let _ = chooser.set_current_folder(Some(&gtk4::gio::File::for_path(current_path)));
            }

            let path_entry = path_entry_for_picker.clone();
            chooser.run_async(move |chooser, response| {
                if response == gtk4::ResponseType::Accept {
                    if let Some(path) = chooser.file().and_then(|file| file.path()) {
                        path_entry.set_text(&Self::display_custom_path(&path));
                    }
                }
                chooser.destroy();
            });
        });

        path_group.add(&path_entry);
        content.append(&path_group);

        // Búsqueda opcional de subcarpetas (p. ej., "target" o "target/debug")
        let search_group = adw::PreferencesGroup::new();
        search_group.set_description(Some(
            "Leave empty to clean this exact path. When set, every matching subfolder is cleaned instead \u{2014} use a name like \"target\" or a relative path like \"target/debug\".",
        ));
        let search_entry = adw::EntryRow::new();
        search_entry.set_title("Search Subfolders Matching");
        search_group.add(&search_entry);

        let cargo_row = adw::ActionRow::new();
        cargo_row.set_title("Only Rust (Cargo) build folders");
        cargo_row.set_subtitle(
            "Only clean matches that Cargo marked as its own build output (CACHEDIR.TAG). Folders that just share the name are left alone.",
        );
        let cargo_switch = gtk4::Switch::new();
        cargo_switch.set_valign(gtk4::Align::Center);
        cargo_row.add_suffix(&cargo_switch);
        cargo_row.set_activatable_widget(Some(&cargo_switch));
        search_group.add(&cargo_row);

        // Al activar el filtro con una búsqueda vacía se rellena el nombre habitual
        // de la carpeta de Cargo y el borrado de la carpeta completa.
        let search_entry_for_cargo = search_entry.clone();
        cargo_switch.connect_active_notify(move |sw| {
            if sw.is_active() && search_entry_for_cargo.text().trim().is_empty() {
                search_entry_for_cargo.set_text("target");
            }
        });
        content.append(&search_group);

        // Modo de borrado
        let mode_group = adw::PreferencesGroup::new();
        mode_group.set_title("Deletion Mode");

        let files_only = gtk4::CheckButton::with_label("Files only (keep directory structure)");
        files_only.set_active(true);
        mode_group.add(&files_only);

        let files_and_dirs = gtk4::CheckButton::with_label("Files and directories");
        files_and_dirs.set_group(Some(&files_only));
        mode_group.add(&files_and_dirs);

        let files_and_dirs_for_cargo = files_and_dirs.clone();
        cargo_switch.connect_active_notify(move |sw| {
            if sw.is_active() {
                files_and_dirs_for_cargo.set_active(true);
            }
        });

        content.append(&mode_group);

        let scrolled = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vexpand(true)
            .child(&content)
            .build();

        let window_content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        window_content.append(&header);
        window_content.append(&scrolled);

        let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        actions.set_hexpand(true);
        actions.set_margin_top(12);
        actions.set_margin_bottom(12);
        actions.set_margin_start(18);
        actions.set_margin_end(18);
        actions.append(&cancel_button);

        let action_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        action_spacer.set_hexpand(true);
        actions.append(&action_spacer);
        actions.append(&add_button);
        window_content.append(&actions);

        form_window.set_child(Some(&window_content));
        form_window.set_default_widget(Some(&add_button));

        let dialog_parent = parent_window.clone();
        let page = self.downgrade();
        let form_window_weak = form_window.downgrade();
        let name_entry_for_add = name_entry.clone();
        add_button.connect_clicked(move |_| {
            let Some(page) = page.upgrade() else {
                return;
            };
            let name = name_entry_for_add.text().to_string();
            let path = path_entry.text().to_string();
            let search_name = search_entry.text().trim().to_string();
            // El filtro de Cargo solo tiene sentido en una búsqueda de subcarpetas.
            let cargo_only = cargo_switch.is_active() && !search_name.is_empty();
            let mode = if files_and_dirs.is_active() {
                DeletionMode::FilesAndDirectories
            } else {
                DeletionMode::FilesOnly
            };

            if name.is_empty() || path.is_empty() {
                return;
            }

            if let Some(expanded_path) = Self::expand_custom_path(&path) {
                let auditor = SecurityAuditor::new();
                let audit = auditor.audit(&expanded_path);
                if audit.is_safe {
                    if let Some(form_window) = form_window_weak.upgrade() {
                        form_window.close();
                    }
                    if search_name.is_empty() {
                        page.queue_rule_creation(
                            parent_window.as_ref(),
                            name,
                            path,
                            mode,
                            None,
                            false,
                            &expanded_path,
                        );
                    } else {
                        page.show_search_preview(
                            parent_window.as_ref(),
                            name,
                            path,
                            mode,
                            search_name,
                            cargo_only,
                            expanded_path,
                        );
                    }
                } else {
                    let reason = audit
                        .violations
                        .first()
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "Path is not safe for cleanup".to_string());
                    let err_dialog = dialogs::message_dialog(
                        parent_window.as_ref(),
                        "Invalid Path",
                        &format!("The path '{}' is not allowed:\n{}", path, reason),
                    );
                    err_dialog.add_response("ok", "OK");
                    err_dialog.set_default_response(Some("ok"));
                    crate::i18n::translate_widget_tree(&err_dialog);
                    err_dialog.present();
                }
            } else {
                let err_dialog = dialogs::message_dialog(
                    parent_window.as_ref(),
                    "Invalid Path",
                    "Could not expand home directory in path.",
                );
                err_dialog.add_response("ok", "OK");
                err_dialog.set_default_response(Some("ok"));
                crate::i18n::translate_widget_tree(&err_dialog);
                err_dialog.present();
            }
        });

        crate::i18n::translate_widget_tree(&window_content);
        form_window.present(dialog_parent.as_ref());
        name_entry.grab_focus();
    }

    /// Expande la notación de carpeta personal para resolver la ruta elegida por el usuario.
    fn expand_custom_path(path: &str) -> Option<PathBuf> {
        if let Some(relative) = path.strip_prefix("~/") {
            dirs::home_dir().map(|home| home.join(relative))
        } else if path == "~" {
            dirs::home_dir()
        } else {
            Some(PathBuf::from(path))
        }
    }

    /// Abrevia la ruta para mostrarla de forma reconocible en la lista de reglas.
    fn display_custom_path(path: &std::path::Path) -> String {
        if let Some(home) = dirs::home_dir() {
            if path == home {
                return "~/".to_string();
            }
            if let Ok(relative) = path.strip_prefix(home) {
                return format!("~/{}", relative.display());
            }
        }
        path.display().to_string()
    }

    /// Reconoce ubicaciones habituales de limpieza para distinguirlas de rutas que exigen más
    /// cautela.
    fn is_conventional_cleanup_path(path: &std::path::Path) -> bool {
        dirs::cache_dir()
            .into_iter()
            .chain(dirs::state_dir())
            .chain(std::iter::once(PathBuf::from("/tmp")))
            .any(|base| path.starts_with(&base) && path != base.as_path())
    }

    /// Prepara la creación de la regla y sus comprobaciones para validar el objetivo antes de
    /// guardarlo.
    #[allow(clippy::too_many_arguments)]
    fn queue_rule_creation(
        &self,
        window: Option<&gtk4::Window>,
        name: String,
        path: String,
        mode: DeletionMode,
        subfolder_name: Option<String>,
        cargo_only: bool,
        expanded_path: &std::path::Path,
    ) {
        if Self::is_conventional_cleanup_path(expanded_path) {
            self.add_rule(name, path, mode, subfolder_name, cargo_only);
        } else {
            self.confirm_high_risk_rule(window, name, path, mode, subfolder_name, cargo_only);
        }
    }

    /// Busca y presenta las coincidencias antes de guardar la regla para revisar su alcance;
    /// cada limpieza vuelve a buscar e incluye carpetas creadas después.
    #[allow(clippy::too_many_arguments)]
    fn show_search_preview(
        &self,
        window: Option<&gtk4::Window>,
        name: String,
        path: String,
        mode: DeletionMode,
        search_name: String,
        cargo_only: bool,
        root: PathBuf,
    ) {
        if crate::services::Scanner::parse_subfolder_pattern(&search_name).is_none() {
            let err_dialog = dialogs::message_dialog(
                window,
                "Invalid Folder Pattern",
                &format!(
                    "'{}' is not a valid folder search pattern. Use a folder name such as 'target', a relative path such as 'target/debug', without '.' or '..'.",
                    search_name
                ),
            );
            err_dialog.add_response("ok", "OK");
            err_dialog.set_default_response(Some("ok"));
            crate::i18n::translate_widget_tree(&err_dialog);
            err_dialog.present();
            return;
        }

        // Buscar en una carpeta grande como el directorio personal puede tardar
        // un rato, así que el recorrido se hace fuera del hilo de la UI.
        let (sender, receiver) = async_channel::bounded::<Vec<PathBuf>>(1);
        let search_root = root.clone();
        let pattern = search_name.clone();
        crate::runtime().spawn_blocking(move || {
            let _permit = crate::services::scan_jobs::acquire();
            let matches = crate::services::Scanner::new().find_matching_subdirectories_filtered(
                &search_root,
                &pattern,
                cargo_only,
            );
            let _ = sender.send_blocking(matches);
        });

        let page_weak = self.downgrade();
        let parent = window.cloned();
        glib::spawn_future_local(async move {
            let Ok(matches) = receiver.recv().await else {
                return;
            };
            let Some(page_strong) = page_weak.upgrade() else {
                return;
            };
            let window = parent.as_ref();

            let heading = if matches.is_empty() {
                "No Matches Yet".to_string()
            } else {
                format!(
                    "Found {} Match{}",
                    matches.len(),
                    if matches.len() == 1 { "" } else { "es" }
                )
            };
            let body = if matches.is_empty() {
                format!(
                    "No folders matching \"{}\" exist under {} right now. The rule will rescan automatically on every cleanup run and will clean any that appear later.",
                    search_name, path
                )
            } else {
                format!(
                    "Folders matching \"{}\" under {} will be added to the cleanup list:",
                    search_name, path
                )
            };

            let dialog = adw::MessageDialog::new(window, Some(&heading), Some(&body));
            dialogs::prepare_window(&dialog);

            let content = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
            content.set_margin_top(12);
            content.set_margin_bottom(12);
            content.set_margin_start(12);
            content.set_margin_end(12);

            const PREVIEW_LIMIT: usize = 20;
            for match_path in matches.iter().take(PREVIEW_LIMIT) {
                let row_label = gtk4::Label::new(Some(&match_path.display().to_string()));
                row_label.add_css_class("caption");
                row_label.add_css_class("monospace");
                row_label.set_ellipsize(gtk4::pango::EllipsizeMode::Start);
                row_label.set_halign(gtk4::Align::Start);
                content.append(&row_label);
            }
            if matches.len() > PREVIEW_LIMIT {
                let more_label = gtk4::Label::new(Some(&format!(
                    "\u{2026}and {} more",
                    matches.len() - PREVIEW_LIMIT
                )));
                more_label.add_css_class("dim-label");
                more_label.add_css_class("caption");
                more_label.set_halign(gtk4::Align::Start);
                content.append(&more_label);
            }

            if !matches.is_empty() {
                let scrolled = dialogs::scrollable_content(window, &content);
                dialog.set_extra_child(Some(&scrolled));
            }

            dialog.add_response("cancel", "Cancel");
            dialog.add_response("add", "Add Rule");
            dialog.set_response_appearance("add", adw::ResponseAppearance::Suggested);
            dialog.set_default_response(Some("add"));
            dialog.set_close_response("cancel");

            let page = page_strong.downgrade();
            let window_owned = window.cloned();
            dialog.connect_response(None, move |_, response| {
                if response == "add" {
                    if let Some(page) = page.upgrade() {
                        page.queue_rule_creation(
                            window_owned.as_ref(),
                            name.clone(),
                            path.clone(),
                            mode,
                            Some(search_name.clone()),
                            cargo_only,
                            &root,
                        );
                    }
                }
            });
            crate::i18n::translate_widget_tree(&dialog);
            dialog.present();
        });
    }

    /// Solicita una confirmación explícita cuando la regla apunta a una ubicación de mayor
    /// riesgo.
    fn confirm_high_risk_rule(
        &self,
        window: Option<&gtk4::Window>,
        name: String,
        path: String,
        mode: DeletionMode,
        subfolder_name: Option<String>,
        cargo_only: bool,
    ) {
        let scope_note = match &subfolder_name {
            Some(search_name) if cargo_only => format!(
                "The rule searches it for Rust (Cargo) build folders matching \"{}\" and only those folders are cleaned.",
                search_name
            ),
            Some(search_name) => format!(
                "The rule searches it for folders matching \"{}\" and only those folders are cleaned.",
                search_name
            ),
            None => String::new(),
        };
        let dialog = dialogs::message_dialog(
            window,
            "High-Risk Custom Location",
            &format!(
                "{} is outside the normal cache and temporary-data locations. It may contain projects, documents, virtual machines, or other personal data. {}\n\nThe rule will be added disabled and must be enabled manually.",
                path, scope_note
            ),
        );
        dialog.add_response("cancel", "Cancel");
        dialog.add_response("add", "Add Disabled Rule");
        dialog.set_response_appearance("add", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");

        let page = self.downgrade();
        dialog.connect_response(None, move |_, response| {
            if response == "add" {
                if let Some(page) = page.upgrade() {
                    page.add_rule(
                        name.clone(),
                        path.clone(),
                        mode,
                        subfolder_name.clone(),
                        cargo_only,
                    );
                }
            }
        });
        crate::i18n::translate_widget_tree(&dialog);
        dialog.present();
    }

    /// Persiste la regla validada y actualiza la lista para incorporar el nuevo objetivo de
    /// limpieza.
    fn add_rule(
        &self,
        name: String,
        path: String,
        mode: DeletionMode,
        subfolder_name: Option<String>,
        cargo_only: bool,
    ) {
        let storage = self.imp().storage.borrow().as_ref().unwrap().clone();

        let mut rule = CustomRule::new(name, PathBuf::from(path));
        rule.deletion_mode = mode;
        rule.subfolder_name = subfolder_name.filter(|s| !s.trim().is_empty());
        rule.cargo_only = cargo_only && rule.subfolder_name.is_some();

        if let Err(e) = storage.update_custom_rules(|rules| {
            rules.push(rule);
        }) {
            tracing::warn!("Failed to add custom rule: {}", e);
        }

        // Refresca la UI
        self.refresh();
    }

    /// Retira la regla de la configuración y actualiza la lista para dejar de ofrecer ese
    /// objetivo.
    fn delete_rule(&self, rule_id: uuid::Uuid) {
        let storage = self.imp().storage.borrow().as_ref().unwrap().clone();

        if let Err(e) = storage.update_custom_rules(|rules| {
            rules.retain(|r| r.id != rule_id);
        }) {
            tracing::warn!("Failed to delete custom rule: {}", e);
        }

        // Refresca la UI
        self.refresh();
    }

    /// Actualiza la vista con el estado disponible para mantener la información mostrada al
    /// día.
    fn refresh(&self) {
        // Refresco simple: reconstruir la página entera
        while let Some(child) = self.first_child() {
            self.remove(&child);
        }
        self.setup_ui();
    }
}
