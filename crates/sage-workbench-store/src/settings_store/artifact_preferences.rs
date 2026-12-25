use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::query::Query;
use serde::{Deserialize, Serialize};

use super::SettingsStore;
use super::single_row::SingleRow;

const ROW: SingleRow = SingleRow {
    table: "artifact_preferences",
    columns: &["auto_open_artifacts"],
};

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
    connection.script(
        "CREATE TABLE IF NOT EXISTS artifact_preferences (
               singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
               auto_open_artifacts INTEGER NOT NULL CHECK (auto_open_artifacts IN (0, 1))
             ) STRICT;",
    )
}

impl SettingsStore {
    pub fn artifact_preferences(&self) -> AppResult<ArtifactPreferences> {
        Ok(ArtifactPreferences {
            auto_open_artifacts: ROW.choice(&self.lock())?,
        })
    }

    pub fn set_artifact_preferences(
        &self,
        preferences: ArtifactPreferences,
    ) -> AppResult<ArtifactPreferences> {
        ROW.save(&self.lock(), [preferences.auto_open_artifacts])?;
        Ok(preferences)
    }
}
