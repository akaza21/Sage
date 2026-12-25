use std::collections::BTreeMap;

use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::query::Query;

use super::SettingsStore;
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "title_preferences",
    columns: &["enabled", "model_overrides_json"],
};

const MAX_MODEL_OVERRIDES: usize = 16;
const MAX_HARNESS_ID_BYTES: usize = 64;
const MAX_MODEL_ID_BYTES: usize = 128;

use sage_acp_core::TitlePreferences;

fn valid_harness_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_HARNESS_ID_BYTES
        && value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
}

fn valid_model_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_MODEL_ID_BYTES
        && !value.starts_with('-')
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b':' | b'/')
        })
}

fn admit(preferences: TitlePreferences) -> AppResult<TitlePreferences> {
    if preferences.model_overrides.len() > MAX_MODEL_OVERRIDES {
        return Err(AppError::InvalidRequest(
            "too many thread title model overrides".into(),
        ));
    }
    let mut cleaned = BTreeMap::new();
    for (harness, model) in preferences.model_overrides {
        let harness = harness.trim();
        let model = model.trim();
        if model.is_empty() {
            continue;
        }
        if !valid_harness_id(harness) || !valid_model_id(model) {
            return Err(AppError::InvalidRequest(
                "invalid thread title model preference".into(),
            ));
        }
        cleaned.insert(harness.to_owned(), model.to_owned());
    }
    Ok(TitlePreferences {
        enabled: preferences.enabled,
        model_overrides: cleaned,
    })
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS title_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
               model_overrides_json TEXT NOT NULL
             ) STRICT;",
    )
}

impl SettingsStore {
    pub fn title_preferences(&self) -> AppResult<TitlePreferences> {
        let stored = ROW.read(&self.lock(), |row| <(bool, String)>::try_from(row))?;
        let Some((enabled, overrides_json)) = stored else {
            return Ok(TitlePreferences::default());
        };
        let preferences = |model_overrides| TitlePreferences {
            enabled,
            model_overrides,
        };
        let model_overrides = serde_json::from_str(&overrides_json).unwrap_or_default();
        Ok(admit(preferences(model_overrides)).unwrap_or_else(|_| preferences(BTreeMap::new())))
    }

    pub fn set_title_preferences(
        &self,
        preferences: TitlePreferences,
    ) -> AppResult<TitlePreferences> {
        let preferences = admit(preferences)?;
        let json = serde_json::to_string(&preferences.model_overrides)
            .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
        ROW.save(&self.lock(), params![preferences.enabled, json])?;
        Ok(preferences)
    }
}
