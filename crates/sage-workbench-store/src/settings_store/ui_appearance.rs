use rusqlite::{Connection, Transaction, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

const MAX_DISABLED_HARNESSES: usize = 32;
const MAX_HARNESS_ID_BYTES: usize = 64;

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
    Compact,
    #[default]
    Default,
    Comfortable,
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
            preset: "warm".to_owned(),
            background: "#151514".to_owned(),
            foreground: "#F4F3EF".to_owned(),
            accent: "#3898EC".to_owned(),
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
    #[serde(default)]
    pub disabled_harnesses: Vec<String>,
}

impl UiAppearance {
    pub fn is_harness_enabled(&self, harness_id: &str) -> bool {
        !self.disabled_harnesses.iter().any(|id| id == harness_id)
    }
}

impl Default for UiAppearance {
    fn default() -> Self {
        Self {
            font_size: 14,
            density: UiDensity::Default,
            theme: UiTheme::Dark,
            contrast: UiContrast::Default,
            font_family: UiFontFamily::GoogleSans,
            conversation_steps: ConversationSteps::Default,
            conversation_width: ConversationWidth::Default,
            show_context_usage: true,
            reduced_motion: false,
            dark_theme: ThemeColors::default_dark(),
            light_theme: ThemeColors::default_light(),
            disabled_harnesses: Vec::new(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExtendedPrefs {
    #[serde(default)]
    font_size: Option<u8>,
    #[serde(default)]
    density: Option<UiDensity>,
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
    #[serde(default)]
    disabled_harnesses: Vec<String>,
}

impl Default for ExtendedPrefs {
    fn default() -> Self {
        Self {
            font_size: None,
            density: None,
            contrast: UiContrast::Default,
            font_family: UiFontFamily::GoogleSans,
            conversation_steps: ConversationSteps::Default,
            conversation_width: ConversationWidth::Default,
            show_context_usage: true,
            reduced_motion: false,
            dark_theme: ThemeColors::default_dark(),
            light_theme: ThemeColors::default_light(),
            disabled_harnesses: Vec::new(),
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

fn valid_harness_id(raw: &str) -> Option<String> {
    let id = raw.trim();
    if id.is_empty() || id.len() > MAX_HARNESS_ID_BYTES {
        return None;
    }
    id.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
        .then(|| id.to_owned())
}

fn sanitize_disabled_harnesses(raw: Vec<String>) -> Vec<String> {
    let mut cleaned: Vec<String> = raw
        .into_iter()
        .filter_map(|id| valid_harness_id(&id))
        .collect();
    cleaned.sort();
    cleaned.dedup();
    cleaned.truncate(MAX_DISABLED_HARNESSES);
    cleaned
}

fn admitted_ui(mut value: UiAppearance) -> AppResult<UiAppearance> {
    if !matches!(value.font_size, 12 | 13 | 14 | 15 | 16 | 18) {
        return Err(AppError::InvalidRequest(
            "ui appearance is outside the supported values".into(),
        ));
    }
    value.dark_theme = validate_colors(value.dark_theme)?;
    value.light_theme = validate_colors(value.light_theme)?;
    value.disabled_harnesses = sanitize_disabled_harnesses(value.disabled_harnesses);
    Ok(value)
}

fn legacy_font_size(size: u8) -> u8 {
    match size {
        12 | 13 | 14 | 16 => size,
        15 => 14,
        _ => 16,
    }
}

fn legacy_density_str(density: UiDensity) -> &'static str {
    match density {
        UiDensity::Compact => "compact",
        UiDensity::Default | UiDensity::Comfortable => "comfortable",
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
        let row = match connection.query_row(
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
        ) {
            Ok(row) => row,
            Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(UiAppearance::default()),
            Err(error) => return Err(error).db(),
        };
        let (legacy_size, density_str, theme_str, prefs_json) = row;
        let legacy_density: UiDensity =
            serde_json::from_value(serde_json::Value::String(density_str))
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
        let density = prefs.density.unwrap_or(legacy_density);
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
            disabled_harnesses: sanitize_disabled_harnesses(prefs.disabled_harnesses),
        })
    }

    pub fn set_ui_appearance(&self, value: UiAppearance) -> AppResult<UiAppearance> {
        let value = admitted_ui(value)?;
        let density = legacy_density_str(value.density);
        let theme = value.theme.as_str();
        let prefs = ExtendedPrefs {
            font_size: Some(value.font_size),
            density: Some(value.density),
            contrast: value.contrast,
            font_family: value.font_family,
            conversation_steps: value.conversation_steps,
            conversation_width: value.conversation_width,
            show_context_usage: value.show_context_usage,
            reduced_motion: value.reduced_motion,
            dark_theme: value.dark_theme.clone(),
            light_theme: value.light_theme.clone(),
            disabled_harnesses: value.disabled_harnesses.clone(),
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

    pub fn disabled_harnesses(&self) -> AppResult<Vec<String>> {
        Ok(self.ui_appearance()?.disabled_harnesses)
    }

    pub fn set_harness_enabled(&self, harness_id: &str, enabled: bool) -> AppResult<Vec<String>> {
        let id = valid_harness_id(harness_id)
            .ok_or_else(|| AppError::InvalidRequest("invalid harness id".into()))?;
        let mut appearance = self.ui_appearance()?;
        appearance.disabled_harnesses.retain(|item| item != &id);
        if !enabled {
            appearance.disabled_harnesses.push(id);
        }
        Ok(self.set_ui_appearance(appearance)?.disabled_harnesses)
    }
}
