use rusqlite::{Connection, params};
use sage_core::error::{AppError, AppResult};
use sage_db::query::Query;

use super::SettingsStore;

pub const MAX_CROSS_HOST_SIDE_THREADS: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrossHostSideThread {
    pub chat_id: String,
    pub child_host_id: String,
    pub parent_thread_id: String,
    pub parent_host_id: String,
    pub created_at_ms: i64,
}

pub(super) fn migrate(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS cross_host_side_threads (
           chat_id TEXT PRIMARY KEY,
           child_host_id TEXT NOT NULL,
           parent_thread_id TEXT NOT NULL,
           parent_host_id TEXT NOT NULL,
           created_at_ms INTEGER NOT NULL
         ) STRICT;",
    )
}

fn validate_token(field: &str, raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.chars().any(char::is_control) {
        return Err(AppError::InvalidRequest(format!("invalid {field}")));
    }
    Ok(trimmed.to_owned())
}

impl SettingsStore {
    pub fn link_cross_host_side_thread(&self, link: &CrossHostSideThread) -> AppResult<()> {
        let chat_id = validate_token("chat_id", &link.chat_id)?;
        let child_host_id = validate_token("child_host_id", &link.child_host_id)?;
        let parent_thread_id = validate_token("parent_thread_id", &link.parent_thread_id)?;
        let parent_host_id = validate_token("parent_host_id", &link.parent_host_id)?;
        if chat_id == parent_thread_id {
            return Err(AppError::InvalidRequest(
                "side thread cannot link to itself".into(),
            ));
        }
        self.change(|transaction| {
            transaction.run(
                "INSERT INTO cross_host_side_threads(
                   chat_id, child_host_id, parent_thread_id, parent_host_id, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(chat_id) DO UPDATE SET
                   child_host_id = excluded.child_host_id,
                   parent_thread_id = excluded.parent_thread_id,
                   parent_host_id = excluded.parent_host_id,
                   created_at_ms = excluded.created_at_ms",
                params![
                    chat_id,
                    child_host_id,
                    parent_thread_id,
                    parent_host_id,
                    link.created_at_ms,
                ],
            )?;
            transaction.run(
                "DELETE FROM cross_host_side_threads WHERE chat_id NOT IN (
                   SELECT chat_id FROM cross_host_side_threads
                   ORDER BY created_at_ms DESC, chat_id DESC LIMIT ?1
                 )",
                [MAX_CROSS_HOST_SIDE_THREADS as i64],
            )?;
            Ok(())
        })
    }

    pub fn cross_host_side_threads(&self) -> AppResult<Vec<CrossHostSideThread>> {
        self.read_connection().rows(
            "SELECT chat_id, child_host_id, parent_thread_id, parent_host_id, created_at_ms
             FROM cross_host_side_threads
             ORDER BY created_at_ms ASC, chat_id ASC
             LIMIT ?1",
            [MAX_CROSS_HOST_SIDE_THREADS as i64],
            |row| {
                Ok(CrossHostSideThread {
                    chat_id: row.get(0)?,
                    child_host_id: row.get(1)?,
                    parent_thread_id: row.get(2)?,
                    parent_host_id: row.get(3)?,
                    created_at_ms: row.get(4)?,
                })
            },
        )
    }

    pub fn unlink_cross_host_side_thread(&self, chat_id: &str) -> AppResult<()> {
        self.lock().run(
            "DELETE FROM cross_host_side_threads WHERE chat_id = ?1 OR parent_thread_id = ?1",
            [chat_id],
        )?;
        Ok(())
    }

    pub(super) fn forget_cross_host_links_for_host(&self, host_id: &str) -> AppResult<()> {
        self.lock().run(
            "DELETE FROM cross_host_side_threads
             WHERE child_host_id = ?1 OR parent_host_id = ?1",
            [host_id],
        )?;
        Ok(())
    }
}
