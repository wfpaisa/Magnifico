use chrono::{DateTime, Datelike, Duration, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    #[serde(default = "default_true")]
    pub automatic_updates: bool,
    #[serde(default)]
    pub download_updates: bool,
    #[serde(default)]
    pub update_checked: i64,
    #[serde(default)]
    pub update_version: Option<String>,
    pub last_cleanup: Option<DateTime<Utc>>,
    #[serde(default)]
    pub scheduled_cleanup_enabled: bool,
    #[serde(default)]
    pub scheduled_cleanup_day: ScheduleDay,
    /// Programación de varios días. `None` significa que este archivo de ajustes es anterior
    /// a la interfaz de selección múltiple y debe recurrir a `scheduled_cleanup_day`.
    #[serde(default)]
    pub scheduled_cleanup_days: Option<Vec<ScheduleDay>>,
    #[serde(default = "default_scheduled_cleanup_hour")]
    pub scheduled_cleanup_hour: u8,
    #[serde(default)]
    pub scheduled_cleanup_minute: u8,
    /// Cuándo empezó la última limpieza programada, o cuándo se cambió la
    /// programación por última vez. Un turno posterior a este instante sigue
    /// pendiente, así que las limpiezas perdidas mientras el equipo estaba
    /// apagado o suspendido se ejecutan más tarde.
    #[serde(default)]
    pub last_scheduled_cleanup: Option<DateTime<Utc>>,
    #[serde(default)]
    pub application_log_cleanup_enabled: bool,
    #[serde(default)]
    pub system_journal_cleanup_enabled: bool,
    #[serde(default = "default_log_retention_days")]
    pub log_retention_days: u32,
    pub max_files_per_operation: usize,
    /// Máximo en bytes
    pub max_size_per_operation: u64,
    pub follow_symlinks: bool,
    pub verbose_logging: bool,
    pub color_scheme: ColorScheme,
    #[serde(default)]
    pub language: AppLanguage,
    /// Cómo elimina archivos la limpieza.
    #[serde(default)]
    pub removal_method: RemovalMethod,
    /// Sobrescribe cookies, historial y sesiones del navegador antes de borrarlos,
    /// sea cual sea el modo de eliminación.
    #[serde(default = "default_secure_browser_data")]
    pub secure_browser_data: bool,
    /// Ancho y alto de la ventana principal con los que la dejó el usuario, si los hay.
    #[serde(default)]
    pub window_size: Option<(i32, i32)>,
    /// Busca carpetas de compilación de proyectos abandonados (análisis del panel).
    #[serde(default = "default_true")]
    pub inactive_projects_enabled: bool,
    /// Días sin cambios para que un proyecto cuente como inactivo.
    #[serde(default = "default_inactive_project_days")]
    pub inactive_project_days: u32,
    /// Los proyectos cambiados dentro de estos días empiezan fijados en la pantalla
    /// de limpieza: se muestran, pero nunca se eligen por ti.
    #[serde(default = "default_pin_recent_days")]
    pub pin_recent_days: u32,
    /// Carpetas donde se buscan proyectos.
    #[serde(default = "default_project_folders")]
    pub project_folders: Vec<PathBuf>,
    /// Desenfoca el escritorio detrás de la barra lateral (GTK 4.24 en GNOME 51 o superior).
    #[serde(default = "default_true")]
    pub window_blur: bool,
    #[serde(default = "default_true")]
    pub keep_in_tray: bool,
    #[serde(default)]
    pub review_deleted_apps: bool,
    /// Dispositivo del disco que se analiza, por ejemplo `/dev/nvme1n1p4`. `None` analiza
    /// todos los discos.
    #[serde(default)]
    pub analysis_disk: Option<String>,
}

/// Cómo elimina la limpieza los archivos que seleccionó.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RemovalMethod {
    /// Desenlaza el archivo (rápido; los datos quedan en disco hasta que se reutilicen).
    Permanent,
    /// Mueve los archivos a la papelera para poder restaurarlos.
    Trash,
    /// Sobrescribe cada archivo con datos aleatorios y luego lo desenlaza.
    #[default]
    Secure,
}

impl RemovalMethod {
    /// Convierte la variante a su posición en preferencias para sincronizar el modelo con el
    /// selector de la interfaz.
    pub const fn settings_index(self) -> u32 {
        match self {
            Self::Permanent => 0,
            Self::Trash => 1,
            Self::Secure => 2,
        }
    }

    /// Recupera la variante desde el selector de preferencias y usa un respaldo para índices
    /// desconocidos.
    pub const fn from_settings_index(index: u32) -> Self {
        match index {
            1 => Self::Trash,
            2 => Self::Secure,
            _ => Self::Permanent,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ColorScheme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[repr(u8)]
pub enum AppLanguage {
    #[default]
    Automatic = 0,
    English = 1,
    Greek = 2,
    Italian = 3,
    Spanish = 4,
    German = 5,
    French = 6,
}

impl AppLanguage {
    /// Convierte la variante a su posición en preferencias para sincronizar el modelo con el
    /// selector de la interfaz.
    pub const fn settings_index(self) -> u32 {
        self as u32
    }

    /// Recupera la variante desde el selector de preferencias y usa un respaldo para índices
    /// desconocidos.
    pub const fn from_settings_index(index: u32) -> Self {
        match index {
            1 => Self::English,
            2 => Self::Greek,
            3 => Self::Italian,
            4 => Self::Spanish,
            5 => Self::German,
            6 => Self::French,
            _ => Self::Automatic,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ScheduleDay {
    #[default]
    EveryDay,
    Monday,
    Tuesday,
    Wednesday,
    Thursday,
    Friday,
    Saturday,
    Sunday,
}

impl ScheduleDay {
    /// Proporciona el nombre legible del elemento para mostrarlo en la interfaz.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::EveryDay => "Every day",
            Self::Monday => "Monday",
            Self::Tuesday => "Tuesday",
            Self::Wednesday => "Wednesday",
            Self::Thursday => "Thursday",
            Self::Friday => "Friday",
            Self::Saturday => "Saturday",
            Self::Sunday => "Sunday",
        }
    }

    /// Enumera los días de la semana para construir las opciones de programación.
    pub fn weekdays() -> &'static [Self] {
        &[
            Self::Monday,
            Self::Tuesday,
            Self::Wednesday,
            Self::Thursday,
            Self::Friday,
            Self::Saturday,
            Self::Sunday,
        ]
    }

    /// Comprueba la coincidencia del día para decidir si pertenece a la programación elegida.
    pub fn matches(self, weekday: chrono::Weekday) -> bool {
        match self {
            Self::EveryDay => true,
            Self::Monday => weekday == chrono::Weekday::Mon,
            Self::Tuesday => weekday == chrono::Weekday::Tue,
            Self::Wednesday => weekday == chrono::Weekday::Wed,
            Self::Thursday => weekday == chrono::Weekday::Thu,
            Self::Friday => weekday == chrono::Weekday::Fri,
            Self::Saturday => weekday == chrono::Weekday::Sat,
            Self::Sunday => weekday == chrono::Weekday::Sun,
        }
    }
}

impl AppSettings {
    /// Límites superiores de las restricciones de seguridad expuestas en la página de
    /// ajustes. Los discos grandes son habituales ahora, así que el límite de datos sube
    /// a 32 TiB en lugar del antiguo techo de 1 TiB que impedía limpiar discos completos
    /// de varios TB.
    pub const MAX_FILES_PER_OPERATION_LIMIT: usize = 100_000_000;
    pub const MAX_SIZE_PER_OPERATION_LIMIT: u64 = 32 * 1024u64.pow(4);

    /// Resuelve los días activos y conserva compatibilidad con la antigua preferencia de un
    /// solo día.
    pub fn effective_scheduled_cleanup_days(&self) -> Vec<ScheduleDay> {
        if let Some(saved_days) = self.scheduled_cleanup_days.as_ref() {
            if saved_days.contains(&ScheduleDay::EveryDay) {
                return ScheduleDay::weekdays().to_vec();
            }

            let selected: Vec<_> = ScheduleDay::weekdays()
                .iter()
                .copied()
                .filter(|day| saved_days.contains(day))
                .collect();
            if !selected.is_empty() {
                return selected;
            }
        }

        if self.scheduled_cleanup_day == ScheduleDay::EveryDay {
            ScheduleDay::weekdays().to_vec()
        } else {
            vec![self.scheduled_cleanup_day]
        }
    }

    /// Guarda los días seleccionados para aplicar una programación semanal con varias fechas.
    pub fn set_scheduled_cleanup_days(&mut self, days: Vec<ScheduleDay>) {
        let selected: Vec<_> = ScheduleDay::weekdays()
            .iter()
            .copied()
            .filter(|day| days.contains(day))
            .collect();
        if selected.is_empty() {
            return;
        }

        self.scheduled_cleanup_day = if selected.len() == ScheduleDay::weekdays().len() {
            ScheduleDay::EveryDay
        } else {
            selected[0]
        };
        self.scheduled_cleanup_days = Some(selected);
    }

    /// Reinicia la referencia de programación para no recuperar turnos anteriores al cambio de
    /// horario.
    pub fn mark_schedule_changed(&mut self) {
        self.last_scheduled_cleanup = Some(Utc::now());
    }

    /// Busca el turno más reciente en la zona horaria del momento indicado y omite horas
    /// locales inexistentes, como los saltos de horario de verano, para resolver la
    /// programación correctamente.
    pub fn latest_scheduled_slot<Tz: TimeZone>(&self, now: &DateTime<Tz>) -> Option<DateTime<Tz>> {
        let today = now.date_naive();
        (0..=7).find_map(|days_back| {
            let date = today - Duration::days(days_back);
            if !self.scheduled_cleanup_matches(date.weekday()) {
                return None;
            }
            let local = date.and_hms_opt(
                u32::from(self.scheduled_cleanup_hour),
                u32::from(self.scheduled_cleanup_minute),
                0,
            )?;
            now.timezone()
                .from_local_datetime(&local)
                .earliest()
                .filter(|slot| slot <= now)
        })
    }

    /// Comprueba si hay un turno posterior a la referencia y aún no ejecutado para recuperar
    /// una limpieza pendiente una sola vez.
    pub fn scheduled_cleanup_due<Tz: TimeZone>(&self, now: &DateTime<Tz>) -> bool {
        if !self.scheduled_cleanup_enabled {
            return false;
        }
        let (Some(last_run), Some(slot)) =
            (self.last_scheduled_cleanup, self.latest_scheduled_slot(now))
        else {
            return false;
        };
        slot.with_timezone(&Utc) > last_run
    }

    /// Comprueba si el momento indicado coincide con el horario configurado para decidir cuándo
    /// corresponde limpiar.
    pub fn scheduled_cleanup_matches(&self, weekday: chrono::Weekday) -> bool {
        self.effective_scheduled_cleanup_days()
            .iter()
            .any(|day| day.matches(weekday))
    }

    /// Acota los valores de configuración para impedir límites o horarios fuera de rango.
    pub fn clamp_values(&mut self) {
        self.max_files_per_operation = self
            .max_files_per_operation
            .clamp(100, Self::MAX_FILES_PER_OPERATION_LIMIT);
        // El recorrido de enlaces simbólicos de directorios se retiró porque puede escapar
        // de la raíz de limpieza analizada a través de un componente intermedio de la ruta.
        self.follow_symlinks = false;
        self.max_size_per_operation = self
            .max_size_per_operation
            .clamp(1024 * 1024, Self::MAX_SIZE_PER_OPERATION_LIMIT);
        self.scheduled_cleanup_hour = self.scheduled_cleanup_hour.min(23);
        self.scheduled_cleanup_minute = self.scheduled_cleanup_minute.min(59);
        self.log_retention_days = self.log_retention_days.clamp(1, 3650);
        self.inactive_project_days = self.inactive_project_days.clamp(30, 730);
        self.pin_recent_days = self.pin_recent_days.min(365);
    }
}

impl Default for AppSettings {
    /// Construye los valores iniciales de este tipo para disponer de una configuración de
    /// referencia en las preferencias.
    fn default() -> Self {
        Self {
            automatic_updates: true,
            download_updates: false,
            update_checked: 0,
            update_version: None,
            last_cleanup: None,
            scheduled_cleanup_enabled: false,
            scheduled_cleanup_day: ScheduleDay::EveryDay,
            scheduled_cleanup_days: Some(ScheduleDay::weekdays().to_vec()),
            scheduled_cleanup_hour: default_scheduled_cleanup_hour(),
            scheduled_cleanup_minute: 0,
            last_scheduled_cleanup: None,
            application_log_cleanup_enabled: false,
            system_journal_cleanup_enabled: false,
            log_retention_days: default_log_retention_days(),
            max_files_per_operation: 10000,
            max_size_per_operation: 10 * 1024 * 1024 * 1024, // 10 GB
            follow_symlinks: false,
            verbose_logging: false,
            color_scheme: ColorScheme::System,
            language: AppLanguage::Automatic,
            removal_method: RemovalMethod::Secure,
            secure_browser_data: default_secure_browser_data(),
            window_size: None,
            inactive_projects_enabled: true,
            inactive_project_days: default_inactive_project_days(),
            pin_recent_days: default_pin_recent_days(),
            project_folders: default_project_folders(),
            window_blur: true,
            keep_in_tray: true,
            review_deleted_apps: false,
            analysis_disk: None,
        }
    }
}

/// Proporciona la hora inicial de programación para cargar configuraciones que aún no incluyen
/// ese campo.
const fn default_scheduled_cleanup_hour() -> u8 {
    3
}

/// Proporciona la retención inicial de registros para mantener compatible la carga de
/// configuraciones anteriores.
const fn default_log_retention_days() -> u32 {
    30
}

/// Activa por defecto la protección de datos del navegador al cargar configuraciones que no
/// incluyen esa preferencia.
const fn default_secure_browser_data() -> bool {
    true
}

/// Proporciona un valor afirmativo de respaldo para inicializar opciones ausentes en
/// configuraciones anteriores.
const fn default_true() -> bool {
    true
}

/// Proporciona el plazo inicial de inactividad para evaluar proyectos cuando no hay una
/// preferencia guardada.
const fn default_inactive_project_days() -> u32 {
    90
}

/// Proporciona el plazo de protección de proyectos recientes para no seleccionarlos
/// automáticamente.
const fn default_pin_recent_days() -> u32 {
    7
}

/// Proporciona raíces habituales de proyectos para iniciar la búsqueda con ubicaciones
/// conocidas.
fn default_project_folders() -> Vec<PathBuf> {
    dirs::home_dir().into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verifica que los ajustes se acotan a los rangos admitidos.
    #[test]
    fn test_clamp_values() {
        let mut settings = AppSettings {
            max_files_per_operation: 5000,
            max_size_per_operation: 5 * 1024 * 1024 * 1024,
            ..Default::default()
        };

        // Los valores dentro de los límites no deberían cambiar
        settings.clamp_values();
        assert_eq!(settings.max_files_per_operation, 5000);
        assert_eq!(settings.max_size_per_operation, 5 * 1024 * 1024 * 1024);

        // Los valores por debajo del mínimo deberían ajustarse al alza
        settings.max_files_per_operation = 50;
        settings.max_size_per_operation = 1024;
        settings.clamp_values();
        assert_eq!(settings.max_files_per_operation, 100);
        assert_eq!(settings.max_size_per_operation, 1024 * 1024);

        // Los valores por encima del máximo deberían ajustarse a la baja
        settings.max_files_per_operation = AppSettings::MAX_FILES_PER_OPERATION_LIMIT + 1;
        settings.max_size_per_operation = AppSettings::MAX_SIZE_PER_OPERATION_LIMIT + 1;
        settings.clamp_values();
        assert_eq!(
            settings.max_files_per_operation,
            AppSettings::MAX_FILES_PER_OPERATION_LIMIT
        );
        assert_eq!(
            settings.max_size_per_operation,
            AppSettings::MAX_SIZE_PER_OPERATION_LIMIT
        );

        settings.scheduled_cleanup_hour = 99;
        settings.scheduled_cleanup_minute = 99;
        settings.log_retention_days = 0;
        settings.clamp_values();
        assert_eq!(settings.scheduled_cleanup_hour, 23);
        assert_eq!(settings.scheduled_cleanup_minute, 59);
        assert_eq!(settings.log_retention_days, 1);
    }

    /// Verifica que las preferencias antiguas reciben valores iniciales de programación.
    #[test]
    fn older_settings_gain_schedule_defaults() {
        let mut value = serde_json::to_value(AppSettings::default()).unwrap();
        let object = value.as_object_mut().unwrap();
        object.remove("scheduled_cleanup_enabled");
        object.remove("scheduled_cleanup_day");
        object.remove("scheduled_cleanup_days");
        object.remove("scheduled_cleanup_hour");
        object.remove("scheduled_cleanup_minute");
        object.remove("application_log_cleanup_enabled");
        object.remove("system_journal_cleanup_enabled");
        object.remove("log_retention_days");
        object.remove("language");
        object.remove("last_scheduled_cleanup");

        let settings: AppSettings = serde_json::from_value(value).unwrap();
        assert!(!settings.scheduled_cleanup_enabled);
        assert_eq!(settings.scheduled_cleanup_day, ScheduleDay::EveryDay);
        assert_eq!(
            settings.effective_scheduled_cleanup_days(),
            ScheduleDay::weekdays()
        );
        assert_eq!(settings.scheduled_cleanup_hour, 3);
        assert_eq!(settings.scheduled_cleanup_minute, 0);
        assert!(!settings.application_log_cleanup_enabled);
        assert!(!settings.system_journal_cleanup_enabled);
        assert_eq!(settings.log_retention_days, 30);
        assert_eq!(settings.language, AppLanguage::Automatic);
        assert_eq!(settings.last_scheduled_cleanup, None);
    }

    /// Verifica que las opciones retiradas no impiden cargar configuraciones antiguas.
    #[test]
    fn retired_settings_are_ignored_when_loading_older_json() {
        for enabled in [false, true] {
            let mut value = serde_json::to_value(AppSettings::default()).unwrap();
            let object = value.as_object_mut().unwrap();
            for field in [
                "confirm_before_clean",
                "show_cleanup_summary",
                "check_for_updates",
            ] {
                object.insert(field.to_string(), serde_json::json!(enabled));
            }
            object.insert("max_files_per_operation".into(), serde_json::json!(5000));

            let settings: AppSettings = serde_json::from_value(value).unwrap();
            assert_eq!(settings.max_files_per_operation, 5000);
            let saved = serde_json::to_value(settings).unwrap();
            for field in [
                "confirm_before_clean",
                "show_cleanup_summary",
                "check_for_updates",
            ] {
                assert!(saved.get(field).is_none());
            }
        }
    }

    /// Construye una fecha de prueba para comprobar la programación con momentos reproducibles.
    fn at(day: u32, hour: u32, minute: u32) -> DateTime<Utc> {
        // Octubre de 2026: el día 12 es lunes.
        Utc.with_ymd_and_hms(2026, 10, day, hour, minute, 0)
            .unwrap()
    }

    /// Prepara una programación diaria de prueba para comprobar la recuperación de turnos
    /// pendientes.
    fn daily_at_three() -> AppSettings {
        AppSettings {
            scheduled_cleanup_enabled: true,
            scheduled_cleanup_hour: 3,
            scheduled_cleanup_minute: 0,
            ..AppSettings::default()
        }
    }

    /// Verifica que un turno de limpieza perdido puede ejecutarse después.
    #[test]
    fn a_missed_slot_is_caught_up_later() {
        let mut settings = daily_at_three();
        settings.last_scheduled_cleanup = Some(at(12, 3, 0));

        // Suspendido a las 03:00 del martes, abierto a las 09:00.
        assert!(settings.scheduled_cleanup_due(&at(13, 9, 0)));
    }

    /// Verifica que un turno ya ejecutado no vuelve a disparar la limpieza.
    #[test]
    fn a_slot_that_already_ran_is_not_repeated() {
        let mut settings = daily_at_three();
        settings.last_scheduled_cleanup = Some(at(13, 3, 0) + Duration::seconds(20));

        assert!(!settings.scheduled_cleanup_due(&at(13, 3, 1)));
        assert!(!settings.scheduled_cleanup_due(&at(13, 23, 59)));
        assert!(settings.scheduled_cleanup_due(&at(14, 3, 0)));
    }

    /// Verifica que varios turnos perdidos generan una única ejecución pendiente.
    #[test]
    fn several_missed_slots_mean_one_due_run() {
        let mut settings = daily_at_three();
        settings.last_scheduled_cleanup = Some(at(5, 3, 0));

        let now = at(13, 9, 0);
        assert_eq!(settings.latest_scheduled_slot(&now), Some(at(13, 3, 0)));
        assert!(settings.scheduled_cleanup_due(&now));
    }

    /// Verifica que la programación semanal encuentra el último turno previsto.
    #[test]
    fn weekly_schedule_finds_last_weeks_slot() {
        let mut settings = daily_at_three();
        settings.set_scheduled_cleanup_days(vec![ScheduleDay::Wednesday]);

        // Domingo 18: el último turno de miércoles es el 14.
        let now = at(18, 12, 0);
        assert_eq!(now.weekday(), chrono::Weekday::Sun);
        assert_eq!(settings.latest_scheduled_slot(&now), Some(at(14, 3, 0)));

        settings.last_scheduled_cleanup = Some(at(14, 3, 0));
        assert!(!settings.scheduled_cleanup_due(&now));
        settings.last_scheduled_cleanup = Some(at(7, 3, 0));
        assert!(settings.scheduled_cleanup_due(&now));
    }

    /// Verifica que no se programa una ejecución sin referencia previa o con la opción
    /// deshabilitada.
    #[test]
    fn nothing_is_due_without_a_baseline_or_when_disabled() {
        let mut settings = daily_at_three();
        assert!(!settings.scheduled_cleanup_due(&at(13, 9, 0)));

        settings.last_scheduled_cleanup = Some(at(1, 0, 0));
        settings.scheduled_cleanup_enabled = false;
        assert!(!settings.scheduled_cleanup_due(&at(13, 9, 0)));
    }

    /// Verifica que cambiar el horario reinicia la referencia de recuperación de turnos.
    #[test]
    fn changing_the_schedule_restarts_the_catch_up_window() {
        let mut settings = daily_at_three();
        settings.last_scheduled_cleanup = Some(at(1, 0, 0));
        settings.mark_schedule_changed();

        let now = Utc::now();
        assert!(!settings.scheduled_cleanup_due(&now));
    }

    /// Verifica que la programación de un día solo coincide con ese día de la semana.
    #[test]
    fn schedule_day_matches_only_the_selected_weekday() {
        assert!(ScheduleDay::EveryDay.matches(chrono::Weekday::Sun));
        assert!(ScheduleDay::Wednesday.matches(chrono::Weekday::Wed));
        assert!(!ScheduleDay::Wednesday.matches(chrono::Weekday::Thu));
    }

    /// Verifica que la programación de varios días reconoce cada día elegido.
    #[test]
    fn multi_day_schedule_matches_each_selected_weekday() {
        let mut settings = AppSettings::default();
        settings.set_scheduled_cleanup_days(vec![
            ScheduleDay::Monday,
            ScheduleDay::Wednesday,
            ScheduleDay::Friday,
        ]);

        assert!(settings.scheduled_cleanup_matches(chrono::Weekday::Mon));
        assert!(settings.scheduled_cleanup_matches(chrono::Weekday::Wed));
        assert!(settings.scheduled_cleanup_matches(chrono::Weekday::Fri));
        assert!(!settings.scheduled_cleanup_matches(chrono::Weekday::Tue));
    }

    /// Verifica que las configuraciones antiguas de un solo día conservan su programación.
    #[test]
    fn legacy_single_day_schedule_is_preserved() {
        let mut value = serde_json::to_value(AppSettings::default()).unwrap();
        let object = value.as_object_mut().unwrap();
        object.insert(
            "scheduled_cleanup_day".to_string(),
            serde_json::to_value(ScheduleDay::Wednesday).unwrap(),
        );
        object.remove("scheduled_cleanup_days");

        let settings: AppSettings = serde_json::from_value(value).unwrap();
        assert_eq!(
            settings.effective_scheduled_cleanup_days(),
            vec![ScheduleDay::Wednesday]
        );
    }
}
