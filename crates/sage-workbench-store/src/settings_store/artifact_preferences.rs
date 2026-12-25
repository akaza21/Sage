use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::{SettingsStore, save_choice, saved_choice};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArtifactPreferences {
    pub auto_open_artifacts: bool,
}

impl Default for ArtifactPreferences {
    fn default() -> Self {
        Self {
            auto_open_artifacts: true,
        }
    }
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS artifact_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               auto_open_artifacts INTEGER NOT NULL CHECK (auto_open_artifacts IN (0, 1))
             ) STRICT;",
        )
        .db()?;
    Ok(())
}

impl SettingsStore {
    pub fn artifact_preferences(&self) -> AppResult<ArtifactPreferences> {
        let auto_open_artifacts =
            saved_choice(&self.lock(), "artifact_preferences", "auto_open_artifacts")?;
        Ok(ArtifactPreferences {
            auto_open_artifacts,
        })
    }

    pub fn set_artifact_preferences(
        &self,
        preferences: ArtifactPreferences,
    ) -> AppResult<ArtifactPreferences> {
        save_choice(
            &self.lock(),
            "artifact_preferences",
            "auto_open_artifacts",
            preferences.auto_open_artifacts,
        )?;
        Ok(preferences)
    }
}
