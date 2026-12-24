use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;
use serde_json::Value;

use super::SettingsStore;
use super::editor_settings::{EditorSettings, admit_change, json, read_rows};

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS project_editor_settings (
           project_id TEXT NOT NULL CHECK (length(project_id) BETWEEN 1 AND 512),
           key TEXT NOT NULL CHECK (length(key) BETWEEN 1 AND 128),
           value TEXT NOT NULL CHECK (json_valid(value)),
           PRIMARY KEY (project_id, key)
         ) STRICT, WITHOUT ROWID;",
        )
        .db()
}

impl SettingsStore {
    /// Only the settings this project has of its own.
    pub fn project_editor_settings(&self, project_id: &str) -> AppResult<EditorSettings> {
        let mut settings = EditorSettings::new();
        read_rows(
            &self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
            "SELECT key, value FROM project_editor_settings WHERE project_id = ?1",
            [project_id],
            &mut settings,
        )?;
        Ok(settings)
    }

    /// The person's settings with those of the project on top.
    pub fn editor_settings_in(&self, project_id: &str) -> AppResult<EditorSettings> {
        let mut settings = self.editor_settings()?;
        settings.extend(self.project_editor_settings(project_id)?);
        Ok(settings)
    }

    /// Without a value the project follows the person's setting again.
    pub fn set_project_editor_setting(
        &self,
        project_id: &str,
        key: &str,
        value: Option<&Value>,
    ) -> AppResult<()> {
        let value = match value {
            Some(value) => match admit_change(key, value)? {
                Some((_, value)) => Some(json(&value).to_string()),
                None => return Ok(()),
            },
            None => None,
        };
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match value {
            Some(value) => connection.execute(
                "INSERT INTO project_editor_settings(project_id, key, value) VALUES (?1, ?2, ?3)
                 ON CONFLICT(project_id, key) DO UPDATE SET value = excluded.value",
                params![project_id, key, value],
            ),
            None => connection.execute(
                "DELETE FROM project_editor_settings WHERE project_id = ?1 AND key = ?2",
                [project_id, key],
            ),
        }
        .db()?;
        Ok(())
    }

    pub fn clear_project_editor_settings(&self, project_id: &str) -> AppResult<()> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .execute(
                "DELETE FROM project_editor_settings WHERE project_id = ?1",
                [project_id],
            )
            .db()?;
        Ok(())
    }
}
