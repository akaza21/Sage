use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::query::Query;
use sage_voice::PARAKEET_TDT_V3_MODEL_ID;
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "voice_preferences",
    columns: &["selected_model", "input_device_id", "idle_unload_secs"],
};

pub(super) const DEFAULT_IDLE_UNLOAD_SECS: Option<u32> = Some(300);
pub(super) const MAX_DEVICE_ID_CHARS: usize = 256;

fn is_allowed_idle_unload(secs: Option<u32>) -> bool {
    matches!(secs, None | Some(0) | Some(60) | Some(300) | Some(900))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VoicePreferences {
    pub selected_model: String,
    pub input_device_id: Option<String>,
    pub idle_unload_secs: Option<u32>,
}

impl Default for VoicePreferences {
    fn default() -> Self {
        Self {
            selected_model: PARAKEET_TDT_V3_MODEL_ID.to_owned(),
            input_device_id: None,
            idle_unload_secs: DEFAULT_IDLE_UNLOAD_SECS,
        }
    }
}

fn validate_preferences(mut value: VoicePreferences) -> AppResult<VoicePreferences> {
    if value.selected_model != PARAKEET_TDT_V3_MODEL_ID {
        return Err(AppError::InvalidRequest(
            "selected voice model is not supported".into(),
        ));
    }
    if !is_allowed_idle_unload(value.idle_unload_secs) {
        return Err(AppError::InvalidRequest(
            "idle unload timeout must be 0, 60, 300, 900 seconds, or null (never)".into(),
        ));
    }
    value.input_device_id = value
        .input_device_id
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty() && id != "default");
    if value.input_device_id.as_ref().is_some_and(|id| {
        id.chars().count() > MAX_DEVICE_ID_CHARS || id.chars().any(char::is_control)
    }) {
        return Err(AppError::InvalidRequest(
            "input device id is outside allowed bounds".into(),
        ));
    }
    Ok(value)
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .script(
            "CREATE TABLE IF NOT EXISTS voice_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               selected_model TEXT NOT NULL CHECK (selected_model IN ('parakeet-tdt-0.6b-v3')),
               input_device_id TEXT,
               idle_unload_secs INTEGER CHECK (idle_unload_secs IS NULL OR idle_unload_secs IN (0, 60, 300, 900))
             ) STRICT;",
        )
}

impl SettingsStore {
    pub fn voice_preferences(&self) -> AppResult<VoicePreferences> {
        let stored = ROW.read(&self.lock(), |row| {
            Ok(VoicePreferences {
                selected_model: row.get(0)?,
                input_device_id: row.get(1)?,
                idle_unload_secs: row.get(2)?,
            })
        })?;
        Ok(stored.unwrap_or_default())
    }

    pub fn set_voice_preferences(&self, value: VoicePreferences) -> AppResult<VoicePreferences> {
        let value = validate_preferences(value)?;
        ROW.save(
            &self.lock(),
            params![
                value.selected_model,
                value.input_device_id,
                value.idle_unload_secs
            ],
        )?;
        Ok(value)
    }
}
