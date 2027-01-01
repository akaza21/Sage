use rusqlite::{Transaction, params};
use sage_core::error::{AppError, AppResult, refuse};
use sage_db::columns::add_column;
use sage_db::query::Query;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::SettingsStore;
use super::single_row::SingleRow;
pub use super::theme_colors::ThemeColors;
use super::theme_colors::{ACCENT_VERSION, migrate_default_accents, validate_colors};
use crate::named::Named;

const ROW: SingleRow = SingleRow {
    table: "ui_appearance",
    columns: &["font_size", "density", "theme", "preferences_json"],
};
const FONT_SIZES: [u8; 6] = [12, 13, 14, 15, 16, 18];
pub const DEFAULT_UI_ZOOM_PCT: u16 = 100;
pub const MIN_UI_ZOOM_PCT: u16 = 80;
pub const MAX_UI_ZOOM_PCT: u16 = 150;
pub const UI_ZOOM_STEP_PCT: i16 = 10;
const MAX_DISABLED_HARNESSES: usize = 32;
const MAX_HARNESS_ID_BYTES: usize = 64;

pub fn step_ui_zoom_pct(current: u16, delta_steps: i16) -> u16 {
    let base = i32::from(current.clamp(MIN_UI_ZOOM_PCT, MAX_UI_ZOOM_PCT));
    let delta = i32::from(delta_steps).saturating_mul(i32::from(UI_ZOOM_STEP_PCT));
    base.saturating_add(delta)
        .clamp(i32::from(MIN_UI_ZOOM_PCT), i32::from(MAX_UI_ZOOM_PCT)) as u16
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UiTheme {
    #[default]
    Dark,
    Light,
    System,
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
#[serde(rename_all = "camelCase", default)]
pub struct UiAppearance {
    pub font_size: u8,
    pub zoom_pct: u16,
    pub density: UiDensity,
    #[serde(skip_serializing)]
    pub theme: UiTheme,
    pub contrast: UiContrast,
    pub font_family: UiFontFamily,
    pub conversation_steps: ConversationSteps,
    pub conversation_width: ConversationWidth,
    pub show_context_usage: bool,
    pub reduced_motion: bool,
    pub dark_theme: ThemeColors,
    pub light_theme: ThemeColors,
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
            zoom_pct: DEFAULT_UI_ZOOM_PCT,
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

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SavedAppearance {
    #[serde(flatten)]
    appearance: UiAppearance,
    accent_version: u8,
}

impl SavedAppearance {
    fn read(older: &Map<String, Value>, json: &str) -> Self {
        let mut saved: Map<String, Value> = serde_json::from_str(json).unwrap_or_default();
        saved.retain(|_, value| !value.is_null());
        for (key, value) in older {
            saved.entry(key).or_insert_with(|| value.clone());
        }
        serde_json::from_value(saved.into())
            .or_else(|_| serde_json::from_value(older.clone().into()))
            .unwrap_or_default()
    }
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
    if !FONT_SIZES.contains(&value.font_size)
        || !(MIN_UI_ZOOM_PCT..=MAX_UI_ZOOM_PCT).contains(&value.zoom_pct)
    {
        return refuse("ui appearance is outside the supported values");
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

pub(super) fn migrate(transaction: &Transaction<'_>) -> AppResult<()> {
    transaction.script(
        "CREATE TABLE IF NOT EXISTS ui_appearance (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               font_size INTEGER NOT NULL CHECK (font_size IN (12, 13, 14, 16)),
               density TEXT NOT NULL CHECK (density IN ('comfortable', 'compact'))
             ) STRICT;",
    )?;
    add_column(
        transaction,
        ROW.table,
        "theme",
        "TEXT NOT NULL DEFAULT 'dark' CHECK (theme IN ('dark', 'light', 'system'))",
    )?;
    add_column(
        transaction,
        ROW.table,
        "preferences_json",
        "TEXT NOT NULL DEFAULT '{}'",
    )
}

impl SettingsStore {
    pub fn ui_appearance(&self) -> AppResult<UiAppearance> {
        let stored = ROW.read(&self.read_connection(), |row| {
            <(u8, String, Named<UiTheme>, String)>::try_from(row)
        })?;
        let Some((font_size, density, Named(theme), json)) = stored else {
            return Ok(UiAppearance::default());
        };
        let older = Map::from_iter([
            ("fontSize".to_owned(), font_size.into()),
            ("density".to_owned(), density.into()),
        ]);
        let SavedAppearance {
            mut appearance,
            accent_version,
        } = SavedAppearance::read(&older, &json);
        appearance.theme = theme;
        if !FONT_SIZES.contains(&appearance.font_size) {
            appearance.font_size = font_size;
        }
        if !(MIN_UI_ZOOM_PCT..=MAX_UI_ZOOM_PCT).contains(&appearance.zoom_pct) {
            appearance.zoom_pct = DEFAULT_UI_ZOOM_PCT;
        }
        appearance.dark_theme =
            validate_colors(appearance.dark_theme).unwrap_or_else(|_| ThemeColors::default_dark());
        appearance.light_theme = validate_colors(appearance.light_theme)
            .unwrap_or_else(|_| ThemeColors::default_light());
        migrate_default_accents(
            accent_version,
            &mut appearance.dark_theme,
            &mut appearance.light_theme,
        );
        appearance.disabled_harnesses = sanitize_disabled_harnesses(appearance.disabled_harnesses);
        Ok(appearance)
    }

    pub fn set_ui_appearance(&self, value: UiAppearance) -> AppResult<UiAppearance> {
        let saved = SavedAppearance {
            appearance: admitted_ui(value)?,
            accent_version: ACCENT_VERSION,
        };
        let json = serde_json::to_string(&saved)
            .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
        let value = saved.appearance;
        ROW.save(
            &self.lock(),
            params![
                legacy_font_size(value.font_size),
                legacy_density_str(value.density),
                Named(value.theme),
                json,
            ],
        )?;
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
