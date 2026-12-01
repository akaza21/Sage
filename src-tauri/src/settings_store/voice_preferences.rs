//! Durable voice dictation preferences stored in SQLite (`STRICT` table).

use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use sage_voice::PARAKEET_TDT_V3_MODEL_ID;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

pub const DEFAULT_IDLE_UNLOAD_SECS: Option<u32> = Some(300);
pub const MAX_DEVICE_ID_CHARS: usize = 256;

/// Allowed idle-unload presets:
/// - `Some(0)` -> unload immediately after each dictation ends
/// - `Some(60)` -> 1 minute
/// - `Some(300)` -> 5 minutes (default)
/// - `Some(900)` -> 15 minutes
/// - `None` -> Never (keep loaded until app exit or manual unload)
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

fn validate_preferences(value: VoicePreferences) -> AppResult<VoicePreferences> {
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
    let input_device_id = match value.input_device_id {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed == "default" {
                None
            } else if trimmed.chars().count() > MAX_DEVICE_ID_CHARS
                || trimmed.chars().any(char::is_control)
            {
                return Err(AppError::InvalidRequest(
                    "input device id is outside allowed bounds".into(),
                ));
            } else {
                Some(trimmed.to_owned())
            }
        }
        None => None,
    };
    Ok(VoicePreferences {
        selected_model: value.selected_model,
        input_device_id,
        idle_unload_secs: value.idle_unload_secs,
    })
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS voice_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               selected_model TEXT NOT NULL CHECK (selected_model IN ('parakeet-tdt-0.6b-v3')),
               input_device_id TEXT,
               idle_unload_secs INTEGER CHECK (idle_unload_secs IS NULL OR idle_unload_secs IN (0, 60, 300, 900))
             ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn voice_preferences(&self) -> AppResult<VoicePreferences> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row = connection
            .query_row(
                "SELECT selected_model, input_device_id, idle_unload_secs
                 FROM voice_preferences WHERE singleton = 1",
                [],
                |row| {
                    let selected_model: String = row.get(0)?;
                    let input_device_id: Option<String> = row.get(1)?;
                    let idle_unload_secs: Option<u32> = row.get(2)?;
                    Ok(VoicePreferences {
                        selected_model,
                        input_device_id,
                        idle_unload_secs,
                    })
                },
            )
            .optional()
            .db()?;
        Ok(row.unwrap_or_default())
    }

    pub fn set_voice_preferences(&self, value: VoicePreferences) -> AppResult<VoicePreferences> {
        let validated = validate_preferences(value)?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO voice_preferences(singleton, selected_model, input_device_id, idle_unload_secs)
                 VALUES (1, ?1, ?2, ?3)
                 ON CONFLICT(singleton) DO UPDATE SET
                   selected_model = excluded.selected_model,
                   input_device_id = excluded.input_device_id,
                   idle_unload_secs = excluded.idle_unload_secs",
                params![
                    validated.selected_model,
                    validated.input_device_id,
                    validated.idle_unload_secs,
                ],
            )
            .db()?;
        Ok(validated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voice_preferences_defaults_to_parakeet_v3_and_five_min_idle() {
        let store = SettingsStore::in_memory().unwrap();
        assert_eq!(
            store.voice_preferences().unwrap(),
            VoicePreferences {
                selected_model: "parakeet-tdt-0.6b-v3".into(),
                input_device_id: None,
                idle_unload_secs: Some(300),
            }
        );
    }

    #[test]
    fn voice_preferences_persist_all_idle_presets_and_device() {
        let store = SettingsStore::in_memory().unwrap();
        for idle in [Some(0), Some(60), Some(300), Some(900), None] {
            let next = VoicePreferences {
                selected_model: "parakeet-tdt-0.6b-v3".into(),
                input_device_id: Some("usb-mic-1".into()),
                idle_unload_secs: idle,
            };
            assert_eq!(store.set_voice_preferences(next.clone()).unwrap(), next);
            assert_eq!(store.voice_preferences().unwrap(), next);
        }
    }

    #[test]
    fn voice_preferences_reject_unknown_fields_and_invalid_values() {
        let bad_json = serde_json::json!({
            "selectedModel": "parakeet-tdt-0.6b-v3",
            "inputDeviceId": null,
            "idleUnloadSecs": 300,
            "extra": true
        });
        assert!(serde_json::from_value::<VoicePreferences>(bad_json).is_err());

        let store = SettingsStore::in_memory().unwrap();
        assert!(
            store
                .set_voice_preferences(VoicePreferences {
                    selected_model: "other".into(),
                    input_device_id: None,
                    idle_unload_secs: Some(300),
                })
                .is_err()
        );
        assert!(
            store
                .set_voice_preferences(VoicePreferences {
                    selected_model: "parakeet-tdt-0.6b-v3".into(),
                    input_device_id: None,
                    idle_unload_secs: Some(42),
                })
                .is_err()
        );
    }
}
