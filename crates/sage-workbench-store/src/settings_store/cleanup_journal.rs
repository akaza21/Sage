use rusqlite::{Connection, params};
use sage_core::{error::AppResult, time::now_millis};
use sage_db::query::Query;

use super::SettingsStore;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSidecarPurge {
    pub project_id: String,
    pub chat_id: String,
    pub image_ids: Vec<String>,
    pub created_at: i64,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS pending_sidecar_purges (
           project_id TEXT NOT NULL,
           chat_id TEXT NOT NULL,
           image_ids_json TEXT NOT NULL CHECK (json_valid(image_ids_json)),
           created_at INTEGER NOT NULL,
           PRIMARY KEY (project_id, chat_id)
         ) STRICT;",
    )
}

impl SettingsStore {
    /// Records chats about to be purged from `sage.db` so a crash before
    /// sidecar cleanup (`chat-search.db`, `artifacts.db`, mirrors, blobs,
    /// prompt images, archived thread markers) can be replayed idempotently.
    pub fn record_pending_sidecar_purges(&self, entries: &[PendingSidecarPurge]) -> AppResult<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let now = now_millis();
        self.change(|transaction| {
            for entry in entries {
                let images_json = serde_json::to_string(&entry.image_ids)
                    .unwrap_or_else(|_| "[]".to_owned());
                let created_at = if entry.created_at > 0 {
                    entry.created_at
                } else {
                    now
                };
                transaction.run(
                    "INSERT INTO pending_sidecar_purges(project_id, chat_id, image_ids_json, created_at)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(project_id, chat_id) DO UPDATE SET
                       image_ids_json = excluded.image_ids_json,
                       created_at = MIN(pending_sidecar_purges.created_at, excluded.created_at)",
                    params![entry.project_id, entry.chat_id, images_json, created_at],
                )?;
            }
            Ok(())
        })
    }

    pub fn list_pending_sidecar_purges(&self) -> AppResult<Vec<PendingSidecarPurge>> {
        let connection = self.read_connection();
        connection.rows(
            "SELECT project_id, chat_id, image_ids_json, created_at
             FROM pending_sidecar_purges
             ORDER BY created_at ASC, project_id ASC, chat_id ASC",
            [],
            |row| {
                let images_json: String = row.get(2)?;
                let image_ids: Vec<String> = serde_json::from_str(&images_json).unwrap_or_default();
                Ok(PendingSidecarPurge {
                    project_id: row.get(0)?,
                    chat_id: row.get(1)?,
                    image_ids,
                    created_at: row.get(3)?,
                })
            },
        )
    }

    pub fn clear_pending_sidecar_purges(&self, chats: &[(&str, &str)]) -> AppResult<usize> {
        if chats.is_empty() {
            return Ok(0);
        }
        self.change(|transaction| {
            let mut removed = 0usize;
            for &(project_id, chat_id) in chats {
                removed = removed.saturating_add(transaction.run(
                    "DELETE FROM pending_sidecar_purges WHERE project_id = ?1 AND chat_id = ?2",
                    params![project_id, chat_id],
                )?);
            }
            Ok(removed)
        })
    }
}
