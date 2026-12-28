use std::path::Path;

use rusqlite::{Connection, params};
use sage_core::error::{AppResult, refuse};
use sage_db::query::Query;
use sage_voice::{RECOMMENDED_VOICE_MODEL, VoiceModel};
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use super::backup::table_sql;
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "voice_preferences",
    columns: &[
        "selected_model",
        "input_device_id",
        "idle_unload_secs",
        "model_folder",
    ],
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
    pub model_folder: Option<String>,
}

impl Default for VoicePreferences {
    fn default() -> Self {
        Self {
            selected_model: RECOMMENDED_VOICE_MODEL.id.to_owned(),
            input_device_id: None,
            idle_unload_secs: DEFAULT_IDLE_UNLOAD_SECS,
            model_folder: None,
        }
    }
}

fn validate_preferences(mut value: VoicePreferences) -> AppResult<VoicePreferences> {
    if VoiceModel::by_id(&value.selected_model).is_none() {
        return refuse("selected voice model is not supported");
    }
    if !is_allowed_idle_unload(value.idle_unload_secs) {
        return refuse("idle unload timeout must be 0, 60, 300, 900 seconds, or null (never)");
    }
    value.input_device_id = value
        .input_device_id
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty() && id != "default");
    if value.input_device_id.as_ref().is_some_and(|id| {
        id.chars().count() > MAX_DEVICE_ID_CHARS || id.chars().any(char::is_control)
    }) {
        return refuse("input device id is outside allowed bounds");
    }
    if (value.model_folder.as_ref()).is_some_and(|folder| !Path::new(folder).is_absolute()) {
        return refuse("voice model folder must be a full path");
    }
    Ok(value)
}

const CREATE_TABLE: &str = "CREATE TABLE IF NOT EXISTS voice_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               selected_model TEXT NOT NULL,
               input_device_id TEXT,
               idle_unload_secs INTEGER CHECK (idle_unload_secs IS NULL OR idle_unload_secs IN (0, 60, 300, 900)),
               model_folder TEXT
             ) STRICT;";

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    let sql = table_sql(connection, ROW.table)?;
    if !sql.is_some_and(|sql| sql.contains("selected_model IN")) {
        return connection.script(CREATE_TABLE);
    }
    let recommended = RECOMMENDED_VOICE_MODEL.id;
    connection.script(&format!(
        "ALTER TABLE voice_preferences RENAME TO voice_preferences_one_model;
         {CREATE_TABLE}
         INSERT INTO voice_preferences
           (singleton, selected_model, input_device_id, idle_unload_secs)
           SELECT singleton, '{recommended}', input_device_id, idle_unload_secs
           FROM voice_preferences_one_model;
         DROP TABLE voice_preferences_one_model;"
    ))
}

impl SettingsStore {
    pub fn voice_preferences(&self) -> AppResult<VoicePreferences> {
        let stored = ROW.read(&self.lock(), |row| {
            let selected_model: String = row.get(0)?;
            let known = VoiceModel::by_id(&selected_model).unwrap_or(RECOMMENDED_VOICE_MODEL);
            Ok(VoicePreferences {
                selected_model: known.id.to_owned(),
                input_device_id: row.get(1)?,
                idle_unload_secs: row.get(2)?,
                model_folder: row.get(3)?,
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
                value.idle_unload_secs,
                value.model_folder
            ],
        )?;
        Ok(value)
    }
}
