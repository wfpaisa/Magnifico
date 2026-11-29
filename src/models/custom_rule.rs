use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DeletionMode {
    #[default]
    FilesOnly,
    FilesAndDirectories,
}

impl DeletionMode {
    /// Proporciona el nombre legible del elemento para mostrarlo en la interfaz.
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::FilesOnly => "Files Only",
            Self::FilesAndDirectories => "Files and Directories",
        }
    }

    /// Explica el alcance del elemento para ayudar al usuario a decidir si debe seleccionarlo.
    pub fn description(&self) -> &'static str {
        match self {
            Self::FilesOnly => "Delete files but keep folder structure",
            Self::FilesAndDirectories => "Delete everything including folders",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomRule {
    pub id: Uuid,
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub deletion_mode: DeletionMode,
    pub enabled: bool,
    /// Filtro opcional de patrón de archivos (p. ej., "*.log", "*.tmp")
    pub file_pattern: Option<String>,
    /// Edad mínima de los archivos en días (0 = sin restricción)
    pub min_age_days: u32,
    /// Si se establece, en lugar de limpiar `path` directamente, busca en cada
    /// subdirectorio de `path` carpetas con este nombre exacto y trata cada
    /// coincidencia como un objetivo de limpieza (p. ej., carpetas de compilación "target").
    #[serde(default)]
    pub subfolder_name: Option<String>,
    /// Solo para la búsqueda por subcarpetas: acepta una coincidencia únicamente cuando es
    /// una carpeta de compilación de Cargo, es decir, la carpeta coincidente (o la carpeta
    /// donde el patrón empieza, para patrones como "target/debug") contiene el archivo
    /// `CACHEDIR.TAG` que escribe Cargo. Las carpetas que solo comparten el nombre se dejan
    /// intactas.
    #[serde(default)]
    pub cargo_only: bool,
}

impl CustomRule {
    /// Inicializa el estado y las dependencias de este componente para gestionar las reglas
    /// personalizadas.
    pub fn new(name: impl Into<String>, path: impl Into<PathBuf>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: String::new(),
            path: path.into(),
            deletion_mode: DeletionMode::FilesOnly,
            enabled: false,
            file_pattern: None,
            min_age_days: 0,
            subfolder_name: None,
            cargo_only: false,
        }
    }

    /// Comprueba que hay un patrón de subcarpetas utilizable para activar la búsqueda por
    /// coincidencias.
    pub fn is_subfolder_search(&self) -> bool {
        self.subfolder_name
            .as_deref()
            .map(str::trim)
            .is_some_and(|name| !name.is_empty())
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
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifica que las reglas antiguas sin patrón de subcarpetas siguen cargándose.
    #[test]
    fn legacy_json_without_subfolder_name_still_loads() {
        let json = r#"{
            "id": "0198f6a2-1111-7222-8333-444455556666",
            "name": "Old rule",
            "description": "",
            "path": "/tmp/some-cache",
            "deletion_mode": "FilesOnly",
            "enabled": false,
            "file_pattern": null,
            "min_age_days": 0
        }"#;

        let rule: CustomRule = serde_json::from_str(json).unwrap();
        assert_eq!(rule.name, "Old rule");
        assert!(rule.subfolder_name.is_none());
        assert!(!rule.is_subfolder_search());
        assert!(!rule.cargo_only);
    }

    /// Verifica que un patrón vacío no activa la búsqueda de subcarpetas.
    #[test]
    fn blank_subfolder_names_do_not_enable_search_mode() {
        let mut rule = CustomRule::new("Rule", "/tmp/x");
        assert!(!rule.is_subfolder_search());

        rule.subfolder_name = Some("   ".to_string());
        assert!(!rule.is_subfolder_search());

        rule.subfolder_name = Some("target".to_string());
        assert!(rule.is_subfolder_search());
    }
}
