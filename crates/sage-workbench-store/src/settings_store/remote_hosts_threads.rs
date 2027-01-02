//! Bounded per-host remembered remote thread persistence extracted from
//! `remote_hosts.rs` (#1398). Enforces both row count (`MAX_KEPT_THREADS = 500`)
//! and persisted JSON byte budget (`MAX_KEPT_THREADS_JSON_BYTES = 512 KiB`).

use std::cmp::Reverse;

use rusqlite::{OptionalExtension, params};
use sage_acp_store::ListedThread;
use sage_core::error::{AppError, AppResult};
use sage_db::error::SqliteResultExt;

use super::SettingsStore;
use super::remote_hosts::validate_host_id;

pub const MAX_KEPT_THREADS: usize = 500;
pub const MAX_KEPT_THREADS_JSON_BYTES: usize = 512 * 1024;

impl SettingsStore {
    pub fn save_remote_host_threads(
        &self,
        host_id: &str,
        mut threads: Vec<ListedThread>,
    ) -> AppResult<()> {
        let host_id = validate_host_id(host_id)?;
        threads.sort_by_key(|thread| Reverse(thread.updated_at));
        threads.truncate(MAX_KEPT_THREADS);
        let json = encode_within_budget(&mut threads)?;
        let changed = self.change(|tx| {
            tx.execute(
                "INSERT INTO remote_host_threads (host_id, threads_json)
                 SELECT host_id, ?2 FROM remote_hosts WHERE host_id = ?1
                 ON CONFLICT(host_id) DO UPDATE SET threads_json = excluded.threads_json",
                params![host_id, json],
            )
            .db()
        })?;
        let _ = changed;
        Ok(())
    }

    pub fn remote_host_threads(&self, host_id: &str) -> AppResult<Vec<ListedThread>> {
        let host_id = validate_host_id(host_id)?;
        let json: Option<String> = self
            .read_connection()
            .query_row(
                "SELECT threads_json FROM remote_host_threads WHERE host_id = ?1",
                [host_id],
                |row| row.get(0),
            )
            .optional()
            .db()?;
        json.map_or(Ok(Vec::new()), |json| {
            serde_json::from_str(&json).map_err(|e| AppError::InvalidRequest(e.to_string()))
        })
    }
}

fn encode_within_budget(threads: &mut Vec<ListedThread>) -> AppResult<String> {
    let mut json =
        serde_json::to_string(threads).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    while json.len() > MAX_KEPT_THREADS_JSON_BYTES && !threads.is_empty() {
        let next_len = (threads.len() * 3) / 4;
        threads.truncate(next_len.min(threads.len().saturating_sub(1)));
        json =
            serde_json::to_string(threads).map_err(|e| AppError::InvalidRequest(e.to_string()))?;
    }
    Ok(json)
}
