use crate::models::AppLanguage;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};

static GREEK: Lazy<HashMap<String, String>> = Lazy::new(|| parse_po(include_str!("../po/el.po")));
static ITALIAN: Lazy<HashMap<String, String>> = Lazy::new(|| parse_po(include_str!("../po/it.po")));
static SPANISH: Lazy<HashMap<String, String>> = Lazy::new(|| parse_po(include_str!("../po/es.po")));
static GERMAN: Lazy<HashMap<String, String>> = Lazy::new(|| parse_po(include_str!("../po/de.po")));
static FRENCH: Lazy<HashMap<String, String>> = Lazy::new(|| parse_po(include_str!("../po/fr.po")));

// Guarda el idioma resuelto, para que `Automatic` nunca tenga que inspeccionar
// el entorno mientras se construyen los controles.
static CURRENT_LANGUAGE: AtomicU8 = AtomicU8::new(AppLanguage::English as u8);

/// Cambia el idioma activo para aplicar la preferencia de traducción de la interfaz.
pub fn set_language(language: AppLanguage) {
    let resolved = match language {
        AppLanguage::Automatic => automatic_language(),
        language => language,
    };
    CURRENT_LANGUAGE.store(resolved as u8, Ordering::Relaxed);
}

/// Consulta el idioma activo para mantener coherentes las traducciones de la sesión.
pub fn current_language() -> AppLanguage {
    match CURRENT_LANGUAGE.load(Ordering::Relaxed) {
        value if value == AppLanguage::Greek as u8 => AppLanguage::Greek,
        value if value == AppLanguage::Italian as u8 => AppLanguage::Italian,
        value if value == AppLanguage::Spanish as u8 => AppLanguage::Spanish,
        value if value == AppLanguage::German as u8 => AppLanguage::German,
        value if value == AppLanguage::French as u8 => AppLanguage::French,
        _ => AppLanguage::English,
    }
}

/// Formatea cantidades con separadores de miles para facilitar su lectura en el idioma actual.
pub fn format_count(value: usize) -> String {
    let separator = match current_language() {
        AppLanguage::English => ',',
        AppLanguage::French => '\u{202F}',
        _ => '.',
    };
    group_digits(value, separator)
}

/// Agrupa los dígitos de una cantidad para construir su representación con separadores.
fn group_digits(value: usize, separator: char) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(digit);
    }
    out
}

/// Traduce una cadena del catálogo y conserva el texto de origen cuando no hay traducción.
pub fn tr(source: &str) -> String {
    translation(source).unwrap_or_else(|| source.to_string())
}

/// Busca una entrada en el catálogo activo para resolver el texto traducido.
fn translation(source: &str) -> Option<String> {
    let catalog = match current_language() {
        AppLanguage::Greek => Some(&*GREEK),
        AppLanguage::Italian => Some(&*ITALIAN),
        AppLanguage::Spanish => Some(&*SPANISH),
        AppLanguage::German => Some(&*GERMAN),
        AppLanguage::French => Some(&*FRENCH),
        AppLanguage::Automatic | AppLanguage::English => None,
    };

    catalog
        .and_then(|translations| translations.get(source))
        .filter(|translation| !translation.is_empty())
        .cloned()
}

/// Traduce una plantilla y sustituye sus argumentos para presentar mensajes con valores
/// dinámicos.
pub fn tr_args(source: &str, replacements: &[(&str, &str)]) -> String {
    replacements
        .iter()
        .fold(tr(source), |text, (placeholder, value)| {
            text.replace(placeholder, value)
        })
}

/// Recorre los controles descendientes para aplicar el idioma a toda una vista.
pub fn translate_widget_tree(root: &impl IsA<gtk4::Widget>) {
    translate_widget(root.as_ref());
}

/// Traduce los textos del control compatible para actualizar su presentación.
fn translate_widget(widget: &gtk4::Widget) {
    if let Some(group) = widget.downcast_ref::<adw::PreferencesGroup>() {
        if let Some(title) = translation(group.title().as_str()) {
            group.set_title(&title);
        }
        if let Some(description) = group.description() {
            if let Some(description) = translation(description.as_str()) {
                group.set_description(Some(&description));
            }
        }
    }

    if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>() {
        if let Some(title) = translation(row.title().as_str()) {
            row.set_title(&title);
        }
    }

    if let Some(row) = widget.downcast_ref::<adw::ActionRow>() {
        if let Some(subtitle) = row.subtitle() {
            if let Some(subtitle) = translation(subtitle.as_str()) {
                row.set_subtitle(&subtitle);
            }
        }
    }

    if let Some(title) = widget.downcast_ref::<adw::WindowTitle>() {
        if let Some(translated) = translation(title.title().as_str()) {
            title.set_title(&translated);
        }
        if let Some(translated) = translation(title.subtitle().as_str()) {
            title.set_subtitle(&translated);
        }
    }

    if let Some(label) = widget.downcast_ref::<gtk4::Label>() {
        if let Some(translated) = translation(label.text().as_str()) {
            if label.uses_markup() {
                label.set_markup(&translated);
            } else {
                label.set_text(&translated);
            }
        }
    }

    if let Some(tooltip) = widget.tooltip_text() {
        if let Some(tooltip) = translation(tooltip.as_str()) {
            widget.set_tooltip_text(Some(&tooltip));
        }
    }

    let mut child = widget.first_child();
    while let Some(current) = child {
        child = current.next_sibling();
        translate_widget(&current);
    }
}

/// Deduce el idioma del entorno para elegir la traducción cuando la preferencia es automática.
fn automatic_language() -> AppLanguage {
    ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find_map(|locale| language_from_locale(&locale))
        .unwrap_or(AppLanguage::English)
}

/// Normaliza el identificador regional de Linux para asociarlo a un idioma disponible.
fn language_from_locale(locale: &str) -> Option<AppLanguage> {
    let code = locale
        .split(':')
        .next()
        .unwrap_or(locale)
        .split(['_', '.', '-'])
        .next()
        .unwrap_or(locale)
        .to_ascii_lowercase();

    match code.as_str() {
        "en" | "c" | "posix" => Some(AppLanguage::English),
        "el" => Some(AppLanguage::Greek),
        "it" => Some(AppLanguage::Italian),
        "es" => Some(AppLanguage::Spanish),
        "de" => Some(AppLanguage::German),
        "fr" => Some(AppLanguage::French),
        _ => None,
    }
}

/// Lee entradas simples y multilínea del catálogo PO para construir la tabla de traducciones.
fn parse_po(source: &str) -> HashMap<String, String> {
    #[derive(Clone, Copy)]
    enum Field {
        None,
        Id,
        Translation,
    }

    /// Decodifica el contenido entre comillas del catálogo para recuperar su texto y escapes.
    fn quoted(value: &str) -> String {
        serde_json::from_str::<String>(value.trim()).unwrap_or_default()
    }

    /// Guarda el texto de origen del control para permitir futuras actualizaciones de idioma.
    fn save(catalog: &mut HashMap<String, String>, id: &mut String, translation: &mut String) {
        if !id.is_empty() && !translation.is_empty() {
            catalog.insert(std::mem::take(id), std::mem::take(translation));
        } else {
            id.clear();
            translation.clear();
        }
    }

    let mut catalog = HashMap::new();
    let mut id = String::new();
    let mut translation = String::new();
    let mut field = Field::None;

    for line in source.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("msgid ") {
            save(&mut catalog, &mut id, &mut translation);
            id = quoted(value);
            field = Field::Id;
        } else if let Some(value) = line.strip_prefix("msgstr ") {
            translation = quoted(value);
            field = Field::Translation;
        } else if line.starts_with('"') {
            match field {
                Field::Id => id.push_str(&quoted(line)),
                Field::Translation => translation.push_str(&quoted(line)),
                Field::None => {}
            }
        }
    }
    save(&mut catalog, &mut id, &mut translation);
    catalog
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifica que las cantidades incluyen los separadores de miles esperados.
    #[test]
    fn counts_get_thousands_separators() {
        assert_eq!(group_digits(357963, '.'), "357.963");
        assert_eq!(group_digits(1234567, ','), "1,234,567");
        assert_eq!(group_digits(999, '.'), "999");
        assert_eq!(group_digits(0, '.'), "0");
    }

    /// Verifica que la detección de idioma acepta formatos regionales habituales de Linux.
    #[test]
    fn locale_detection_accepts_common_linux_formats() {
        assert_eq!(
            language_from_locale("el_GR.UTF-8"),
            Some(AppLanguage::Greek)
        );
        assert_eq!(language_from_locale("de-DE"), Some(AppLanguage::German));
        assert_eq!(language_from_locale("fr:en"), Some(AppLanguage::French));
        assert_eq!(language_from_locale("ja_JP.UTF-8"), None);
    }

    /// Verifica que cada idioma de interfaz cubre todo el catálogo de la plantilla.
    #[test]
    fn every_interface_language_translates_the_whole_template() {
        // Las entradas de la plantilla tienen traducciones vacías, que el lector
        // descarta, así que dales un marcador para recoger los identificadores de
        // mensaje.
        let template = include_str!("../po/magnifico.pot").replace("msgstr \"\"", "msgstr \"x\"");
        let ids: Vec<String> = parse_po(&template).into_keys().collect();
        assert!(ids.len() > 100, "template parsed suspiciously few entries");

        let catalogs = [
            ("el", &*GREEK),
            ("it", &*ITALIAN),
            ("es", &*SPANISH),
            ("de", &*GERMAN),
            ("fr", &*FRENCH),
        ];
        for (language, catalog) in catalogs {
            let missing: Vec<&String> =
                ids.iter().filter(|id| !catalog.contains_key(*id)).collect();
            assert!(missing.is_empty(), "{language} is missing {missing:?}");
        }
    }

    /// Verifica que cada idioma incluye las explicaciones de las cachés.
    #[test]
    fn every_language_translates_cache_explanations() {
        for catalog in [&*GREEK, &*ITALIAN, &*SPANISH, &*GERMAN, &*FRENCH] {
            for entry in crate::models::explanations::EXPLANATIONS {
                assert!(catalog.contains_key(entry.title), "{}", entry.title);
                assert!(catalog.contains_key(entry.text), "{}", entry.text);
            }
        }
    }

    /// Verifica que el lector PO admite valores de una línea y multilínea.
    #[test]
    fn po_parser_reads_single_and_multiline_values() {
        let catalog = parse_po("msgid \"Hello\"\nmsgstr \"Bonjour\"\n\nmsgid \"Long \"\n\"text\"\nmsgstr \"Texte \"\n\"long\"\n");
        assert_eq!(catalog.get("Hello").map(String::as_str), Some("Bonjour"));
        assert_eq!(
            catalog.get("Long text").map(String::as_str),
            Some("Texte long")
        );
    }
}
