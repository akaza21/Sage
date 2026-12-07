use rusqlite::{Connection, Transaction, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiTheme {
    #[default]
    Dark,
    Light,
    System,
}

impl UiTheme {
    fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Light => "light",
            Self::System => "system",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiDensity {
    #[default]
    Comfortable,
    Compact,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiContrast {
    #[default]
    Default,
    Strong,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiFontFamily {
    #[default]
    GoogleSans,
    System,
    Serif,
    Mono,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConversationSteps {
    #[default]
    Default,
    Verbose,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConversationWidth {
    Narrow,
    #[default]
    Default,
    Wide,
    Fill,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThemeColors {
    pub preset: String,
    pub background: String,
    pub foreground: String,
    pub accent: String,
}

impl ThemeColors {
    pub(crate) fn default_dark() -> Self {
        Self {
            preset: "onyx".to_owned(),
            background: "#070708".to_owned(),
            foreground: "#FFFFFF".to_owned(),
            accent: "#4C9DF3".to_owned(),
        }
    }

    pub(crate) fn default_light() -> Self {
        Self {
            preset: "default".to_owned(),
            background: "#FFFFFF".to_owned(),
            foreground: "#111114".to_owned(),
            accent: "#2563EB".to_owned(),
        }
    }
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiAppearance {
    pub font_size: u8,
    pub density: UiDensity,
    #[serde(default)]
    pub theme: UiTheme,
    #[serde(default)]
    pub contrast: UiContrast,
    #[serde(default)]
    pub font_family: UiFontFamily,
    #[serde(default)]
    pub conversation_steps: ConversationSteps,
    #[serde(default)]
    pub conversation_width: ConversationWidth,
    #[serde(default = "default_true")]
    pub show_context_usage: bool,
    #[serde(default)]
    pub reduced_motion: bool,
    #[serde(default = "ThemeColors::default_dark")]
    pub dark_theme: ThemeColors,
    #[serde(default = "ThemeColors::default_light")]
    pub light_theme: ThemeColors,
}

impl Default for UiAppearance {
    fn default() -> Self {
        Self {
            font_size: 14,
            density: UiDensity::Comfortable,
            theme: UiTheme::Dark,
            contrast: UiContrast::Default,
            font_family: UiFontFamily::GoogleSans,
            conversation_steps: ConversationSteps::Default,
            conversation_width: ConversationWidth::Default,
            show_context_usage: true,
            reduced_motion: false,
            dark_theme: ThemeColors::default_dark(),
            light_theme: ThemeColors::default_light(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtendedPrefs {
    #[serde(default)]
    font_size: Option<u8>,
    #[serde(default)]
    contrast: UiContrast,
    #[serde(default)]
    font_family: UiFontFamily,
    #[serde(default)]
    conversation_steps: ConversationSteps,
    #[serde(default)]
    conversation_width: ConversationWidth,
    #[serde(default = "default_true")]
    show_context_usage: bool,
    #[serde(default)]
    reduced_motion: bool,
    #[serde(default = "ThemeColors::default_dark")]
    dark_theme: ThemeColors,
    #[serde(default = "ThemeColors::default_light")]
    light_theme: ThemeColors,
}

impl Default for ExtendedPrefs {
    fn default() -> Self {
        Self {
            font_size: None,
            contrast: UiContrast::Default,
            font_family: UiFontFamily::GoogleSans,
            conversation_steps: ConversationSteps::Default,
            conversation_width: ConversationWidth::Default,
            show_context_usage: true,
            reduced_motion: false,
            dark_theme: ThemeColors::default_dark(),
            light_theme: ThemeColors::default_light(),
        }
    }
}

fn validate_hex(value: &str) -> AppResult<String> {
    let bytes = value.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' || !bytes[1..].iter().all(u8::is_ascii_hexdigit) {
        return Err(AppError::InvalidRequest(
            "theme color must be a #RRGGBB hex value".into(),
        ));
    }
    Ok(value.to_ascii_uppercase())
}

fn validate_colors(colors: ThemeColors) -> AppResult<ThemeColors> {
    let preset = colors.preset.trim();
    if preset.is_empty()
        || preset.len() > 32
        || !preset
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b' '))
    {
        return Err(AppError::InvalidRequest(
            "theme preset name is outside the supported format".into(),
        ));
    }
    Ok(ThemeColors {
        preset: preset.to_owned(),
        background: validate_hex(&colors.background)?,
        foreground: validate_hex(&colors.foreground)?,
        accent: validate_hex(&colors.accent)?,
    })
}

fn admitted_ui(mut value: UiAppearance) -> AppResult<UiAppearance> {
    if !matches!(value.font_size, 12 | 13 | 14 | 15 | 16 | 18) {
        return Err(AppError::InvalidRequest(
            "ui appearance is outside the supported values".into(),
        ));
    }
    value.dark_theme = validate_colors(value.dark_theme)?;
    value.light_theme = validate_colors(value.light_theme)?;
    Ok(value)
}

fn legacy_font_size(size: u8) -> u8 {
    match size {
        12 | 13 | 14 | 16 => size,
        15 => 14,
        _ => 16,
    }
}

pub(super) fn migrate(
    transaction: &Transaction<'_>,
    table_has_column: fn(&Connection, &str, &str) -> AppResult<bool>,
) -> AppResult<()> {
    transaction
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS ui_appearance (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               font_size INTEGER NOT NULL CHECK (font_size IN (12, 13, 14, 16)),
               density TEXT NOT NULL CHECK (density IN ('comfortable', 'compact'))
             ) STRICT;",
        )
        .db()?;
    if !table_has_column(transaction, "ui_appearance", "theme")? {
        transaction
            .execute_batch(
                "ALTER TABLE ui_appearance
                 ADD COLUMN theme TEXT NOT NULL DEFAULT 'dark'
                 CHECK (theme IN ('dark', 'light', 'system'));",
            )
            .db()?;
    }
    if !table_has_column(transaction, "ui_appearance", "preferences_json")? {
        transaction
            .execute_batch(
                "ALTER TABLE ui_appearance
                 ADD COLUMN preferences_json TEXT NOT NULL DEFAULT '{}';",
            )
            .db()?;
    }
    Ok(())
}

impl SettingsStore {
    pub fn ui_appearance(&self) -> AppResult<UiAppearance> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row = connection
            .query_row(
                "SELECT font_size, density, theme, preferences_json
                 FROM ui_appearance WHERE singleton = 1",
                [],
                |row| {
                    Ok((
                        row.get::<_, u8>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .or_else(|error| match error {
                rusqlite::Error::QueryReturnedNoRows => Ok((
                    14,
                    "comfortable".to_owned(),
                    "dark".to_owned(),
                    "{}".to_owned(),
                )),
                error => Err(error),
            })
            .db()?;
        let (legacy_size, density_str, theme_str, prefs_json) = row;
        let density: UiDensity = serde_json::from_value(serde_json::Value::String(density_str))
            .map_err(|_| {
                rusqlite::Error::FromSqlConversionFailure(
                    1,
                    rusqlite::types::Type::Text,
                    Box::new(std::fmt::Error),
                )
            })
            .db()?;
        let theme: UiTheme = serde_json::from_value(serde_json::Value::String(theme_str))
            .map_err(|_| {
                rusqlite::Error::FromSqlConversionFailure(
                    2,
                    rusqlite::types::Type::Text,
                    Box::new(std::fmt::Error),
                )
            })
            .db()?;
        let prefs: ExtendedPrefs = serde_json::from_str(&prefs_json).unwrap_or_default();
        let font_size = prefs
            .font_size
            .filter(|size| matches!(size, 12 | 13 | 14 | 15 | 16 | 18))
            .unwrap_or(legacy_size);
        let dark_theme =
            validate_colors(prefs.dark_theme).unwrap_or_else(|_| ThemeColors::default_dark());
        let light_theme =
            validate_colors(prefs.light_theme).unwrap_or_else(|_| ThemeColors::default_light());
        Ok(UiAppearance {
            font_size,
            density,
            theme,
            contrast: prefs.contrast,
            font_family: prefs.font_family,
            conversation_steps: prefs.conversation_steps,
            conversation_width: prefs.conversation_width,
            show_context_usage: prefs.show_context_usage,
            reduced_motion: prefs.reduced_motion,
            dark_theme,
            light_theme,
        })
    }

    pub fn set_ui_appearance(&self, value: UiAppearance) -> AppResult<UiAppearance> {
        let value = admitted_ui(value)?;
        let density = match value.density {
            UiDensity::Comfortable => "comfortable",
            UiDensity::Compact => "compact",
        };
        let theme = value.theme.as_str();
        let prefs = ExtendedPrefs {
            font_size: Some(value.font_size),
            contrast: value.contrast,
            font_family: value.font_family,
            conversation_steps: value.conversation_steps,
            conversation_width: value.conversation_width,
            show_context_usage: value.show_context_usage,
            reduced_motion: value.reduced_motion,
            dark_theme: value.dark_theme.clone(),
            light_theme: value.light_theme.clone(),
        };
        let prefs_json = serde_json::to_string(&prefs)
            .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO ui_appearance(singleton, font_size, density, theme, preferences_json)
                 VALUES (1, ?1, ?2, ?3, ?4)
                 ON CONFLICT(singleton) DO UPDATE SET
                   font_size=excluded.font_size,
                   density=excluded.density,
                   theme=excluded.theme,
                   preferences_json=excluded.preferences_json",
                params![
                    legacy_font_size(value.font_size),
                    density,
                    theme,
                    prefs_json
                ],
            )
            .db()?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_extended_appearance_and_validates_hex_colors() {
        let store = SettingsStore::in_memory().unwrap();
        assert_eq!(store.ui_appearance().unwrap(), UiAppearance::default());
        let custom = UiAppearance {
            font_size: 18,
            density: UiDensity::Compact,
            theme: UiTheme::System,
            contrast: UiContrast::Strong,
            font_family: UiFontFamily::System,
            conversation_steps: ConversationSteps::Verbose,
            conversation_width: ConversationWidth::Wide,
            show_context_usage: false,
            reduced_motion: true,
            dark_theme: ThemeColors {
                preset: "nord".into(),
                background: "#2e3440".into(),
                foreground: "#eceff4".into(),
                accent: "#88c0d0".into(),
            },
            light_theme: ThemeColors {
                preset: "custom".into(),
                background: "#faf8f5".into(),
                foreground: "#1e1e1e".into(),
                accent: "#0055cc".into(),
            },
        };
        let saved = store.set_ui_appearance(custom).unwrap();
        assert_eq!(saved.dark_theme.background, "#2E3440");
        assert_eq!(saved.font_size, 18);
        assert_eq!(store.ui_appearance().unwrap(), saved);

        let mut bad_hex = saved.clone();
        bad_hex.dark_theme.accent = "red; background:url(x)".into();
        assert!(store.set_ui_appearance(bad_hex).is_err());

        let mut bad_size = saved;
        bad_size.font_size = 11;
        assert!(store.set_ui_appearance(bad_size).is_err());
    }

    #[test]
    fn migrates_legacy_ui_appearance_rows_without_preferences_json() {
        let directory =
            std::env::temp_dir().join(format!("sage-ui-migrate-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("settings.db");
        {
            let connection = Connection::open(&path).unwrap();
            connection
                .execute_batch(
                    "CREATE TABLE ui_appearance (
                       singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
                       font_size INTEGER NOT NULL CHECK (font_size IN (12, 13, 14, 16)),
                       density TEXT NOT NULL CHECK (density IN ('comfortable', 'compact')),
                       theme TEXT NOT NULL DEFAULT 'dark' CHECK (theme IN ('dark', 'light', 'system'))
                     ) STRICT;
                     INSERT INTO ui_appearance VALUES (1, 13, 'compact', 'light');",
                )
                .unwrap();
        }
        let store = SettingsStore::open(&path).unwrap();
        assert_eq!(
            store.ui_appearance().unwrap(),
            UiAppearance {
                font_size: 13,
                density: UiDensity::Compact,
                theme: UiTheme::Light,
                ..UiAppearance::default()
            }
        );
        drop(store);
        std::fs::remove_dir_all(directory).unwrap();
    }
}
