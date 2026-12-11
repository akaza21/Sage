use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use super::SettingsStore;

pub(super) const MAX_DRAFT_CATALOGS: usize = 32;

pub(super) const MAX_DRAFT_CATALOG_BYTES: usize = 384 * 1024;
const MAX_KEY_BYTES: usize = 512;

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS draft_command_catalogs (
           harness_id TEXT NOT NULL CHECK (length(CAST(harness_id AS BLOB)) BETWEEN 1 AND 512),
           -- '' is the list a harness reports outside any project.
           project_id TEXT NOT NULL CHECK (length(CAST(project_id AS BLOB)) <= 512),
           commands_json TEXT NOT NULL,
           sequence INTEGER NOT NULL,
           PRIMARY KEY (harness_id, project_id)
         ) STRICT;",
        )
        .db()?;
    Ok(())
}

fn admitted(harness_id: &str, project_id: &str) -> AppResult<()> {
    if harness_id.is_empty() || harness_id.len() > MAX_KEY_BYTES || project_id.len() > MAX_KEY_BYTES
    {
        return Err(AppError::InvalidRequest(
            "draft command catalog key is invalid".into(),
        ));
    }
    Ok(())
}

impl SettingsStore {
    pub fn record_draft_commands(
        &self,
        harness_id: &str,
        project_id: &str,
        commands_json: &str,
    ) -> AppResult<bool> {
        admitted(harness_id, project_id)?;
        if commands_json.len() > MAX_DRAFT_CATALOG_BYTES {
            return Err(AppError::ResourceLimit(
                "draft command catalog exceeds its bound".into(),
            ));
        }
        let mut connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let transaction = connection.transaction().db()?;
        let stored: Option<String> = transaction
            .query_row(
                "SELECT commands_json FROM draft_command_catalogs
             WHERE harness_id = ?1 AND project_id = ?2",
                params![harness_id, project_id],
                |row| row.get(0),
            )
            .optional()
            .db()?;
        transaction
            .execute(
                "INSERT INTO draft_command_catalogs(harness_id, project_id, commands_json, sequence)
             VALUES (?1, ?2, ?3,
               (SELECT COALESCE(MAX(sequence), 0) + 1 FROM draft_command_catalogs))
             ON CONFLICT(harness_id, project_id) DO UPDATE SET
               commands_json = excluded.commands_json, sequence = excluded.sequence",
                params![harness_id, project_id, commands_json],
            )
            .db()?;
        transaction
            .execute(
                "DELETE FROM draft_command_catalogs WHERE rowid IN (
               SELECT rowid FROM draft_command_catalogs ORDER BY sequence DESC
               LIMIT -1 OFFSET ?1)",
                [MAX_DRAFT_CATALOGS as i64],
            )
            .db()?;
        transaction.commit().db()?;
        Ok(stored.as_deref() != Some(commands_json))
    }

    pub fn draft_commands(&self, harness_id: &str, project_id: &str) -> AppResult<Option<String>> {
        admitted(harness_id, project_id)?;
        let connection = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        connection
            .query_row(
                "SELECT commands_json FROM draft_command_catalogs WHERE harness_id = ?1
             ORDER BY project_id = ?2 DESC, sequence DESC LIMIT 1",
                params![harness_id, project_id],
                |row| row.get(0),
            )
            .optional()
            .db()
    }
}
