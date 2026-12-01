use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

const MAX_MODEL_OVERRIDES: usize = 16;
const MAX_HARNESS_ID_BYTES: usize = 64;
const MAX_MODEL_ID_BYTES: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TitlePreferences {
    pub enabled: bool,
    #[serde(default)]
    pub model_overrides: BTreeMap<String, String>,
}

impl Default for TitlePreferences {
    fn default() -> Self {
        Self {
            enabled: true,
            model_overrides: BTreeMap::new(),
        }
    }
}

impl TitlePreferences {
    pub fn model_for_binding(&self, binding_id: &str) -> Option<&str> {
        let harness = match binding_id {
            "claude-code-sdk" => "claude-code",
            "codex-app-server" => "codex",
            "pi-rpc" => "pi",
            other => other,
        };
        self.model_overrides
            .get(harness)
            .or_else(|| self.model_overrides.get(binding_id))
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }
}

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
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS title_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               enabled INTEGER NOT NULL CHECK (enabled IN (0, 1)),
               model_overrides_json TEXT NOT NULL
             ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn title_preferences(&self) -> AppResult<TitlePreferences> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stored = connection
            .query_row(
                "SELECT enabled, model_overrides_json FROM title_preferences WHERE singleton = 1",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .db()?;
        let Some((enabled, overrides_json)) = stored else {
            return Ok(TitlePreferences::default());
        };
        let model_overrides =
            serde_json::from_str::<BTreeMap<String, String>>(&overrides_json).unwrap_or_default();
        Ok(admit(TitlePreferences {
            enabled: enabled != 0,
            model_overrides,
        })
        .unwrap_or_else(|_| TitlePreferences {
            enabled: enabled != 0,
            model_overrides: BTreeMap::new(),
        }))
    }

    pub fn set_title_preferences(
        &self,
        preferences: TitlePreferences,
    ) -> AppResult<TitlePreferences> {
        let preferences = admit(preferences)?;
        let json = serde_json::to_string(&preferences.model_overrides)
            .map_err(|error| AppError::InvalidRequest(error.to_string()))?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO title_preferences (singleton, enabled, model_overrides_json)
                 VALUES (1, ?1, ?2)
                 ON CONFLICT(singleton) DO UPDATE SET
                   enabled = excluded.enabled,
                   model_overrides_json = excluded.model_overrides_json",
                params![i64::from(preferences.enabled), json],
            )
            .db()?;
        Ok(preferences)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_title_preferences_across_reopen_and_rejects_flag_injection() {
        let dir = std::env::temp_dir().join(format!("sage-title-prefs-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.db");
        let store = SettingsStore::open(&path).unwrap();
        assert_eq!(
            store.title_preferences().unwrap(),
            TitlePreferences::default()
        );

        let mut overrides = BTreeMap::new();
        overrides.insert("claude-code".into(), "claude-haiku-4-5-20251001".into());
        overrides.insert("codex".into(), "gpt-5.4-mini".into());
        let saved = store
            .set_title_preferences(TitlePreferences {
                enabled: false,
                model_overrides: overrides,
            })
            .unwrap();
        assert!(!saved.enabled);
        assert_eq!(
            saved.model_for_binding("claude-code-sdk"),
            Some("claude-haiku-4-5-20251001")
        );
        assert_eq!(
            saved.model_for_binding("codex-app-server"),
            Some("gpt-5.4-mini")
        );
        drop(store);

        let reopened = SettingsStore::open(&path).unwrap();
        assert_eq!(reopened.title_preferences().unwrap(), saved);

        let mut bad = BTreeMap::new();
        bad.insert("claude-code".into(), "--dangerously-skip".into());
        assert!(
            reopened
                .set_title_preferences(TitlePreferences {
                    enabled: true,
                    model_overrides: bad,
                })
                .is_err()
        );
        drop(reopened);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
