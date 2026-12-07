use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde::{Deserialize, Serialize};

use super::SettingsStore;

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
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stored = connection
            .query_row(
                "SELECT auto_open_artifacts FROM artifact_preferences WHERE singleton = 1",
                [],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .db()?;
        Ok(ArtifactPreferences {
            auto_open_artifacts: stored != Some(0),
        })
    }

    pub fn set_artifact_preferences(
        &self,
        preferences: ArtifactPreferences,
    ) -> AppResult<ArtifactPreferences> {
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .execute(
                "INSERT INTO artifact_preferences (singleton, auto_open_artifacts)
                 VALUES (1, ?1)
                 ON CONFLICT(singleton) DO UPDATE SET auto_open_artifacts = excluded.auto_open_artifacts",
                params![i64::from(preferences.auto_open_artifacts)],
            )
            .db()?;
        Ok(preferences)
    }
}
