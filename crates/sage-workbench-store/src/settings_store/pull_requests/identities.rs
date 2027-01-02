//! Persisted host account-identity fingerprints and per-host PR metadata purge (`#1434`).

use std::collections::HashMap;

use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_db::query::Query;

use super::clip;
use crate::settings_store::SettingsStore;

const CREATE_IDENTITIES_SQL: &str = "CREATE TABLE IF NOT EXISTS pull_request_host_identities (
    host TEXT PRIMARY KEY,
    identity TEXT NOT NULL
) STRICT";

fn has_identities_table(connection: &Connection) -> AppResult<bool> {
    let exists: Option<i64> = connection.maybe(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'pull_request_host_identities'",
        [],
        |row| row.get(0),
    )?;
    Ok(exists.is_some())
}

impl SettingsStore {
    /// Resets all cached PR metadata columns for `host` to `NULL` (`state = 'unknown'`)
    /// while preserving `chat_pull_request_links`, preventing private PR details from
    /// leaking across account switches or restarts (`#1434`).
    pub fn clear_pull_request_metadata_for_host(&self, host: &str) -> AppResult<()> {
        let host = clip(host, 253).to_ascii_lowercase();
        if host.is_empty() {
            return Ok(());
        }
        self.lock().run(
            "UPDATE pull_requests SET
               title = NULL,
               state = 'unknown',
               head_ref = NULL,
               base_ref = NULL,
               author = NULL,
               body_preview = NULL,
               merged_at_ms = NULL,
               closed_at_ms = NULL,
               updated_at_ms = NULL,
               last_error = NULL,
               fetched_at_ms = NULL,
               checks_passed = NULL,
               checks_failed = NULL,
               checks_running = NULL,
               review = NULL,
               additions = NULL,
               deletions = NULL,
               changed_files = NULL,
               mergeable = NULL
             WHERE host = ?1",
            [&host],
        )?;
        self.record_write();
        Ok(())
    }

    /// Reads persisted non-secret host account-identity fingerprints without running DDL
    /// when the table has not yet been created (`#1434`).
    pub fn pull_request_host_identities(&self) -> AppResult<HashMap<String, u64>> {
        let connection = self.read_connection();
        if !has_identities_table(&connection)? {
            return Ok(HashMap::new());
        }
        let rows: Vec<(String, String)> = connection.rows(
            "SELECT host, identity FROM pull_request_host_identities",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut out = HashMap::with_capacity(rows.len());
        for (host, raw) in rows {
            if let Ok(identity) = raw.parse::<u64>() {
                out.insert(host, identity);
            }
        }
        Ok(out)
    }

    /// Persists the non-secret host account-identity fingerprint for `host` (`#1434`).
    pub fn set_pull_request_host_identity(&self, host: &str, identity: u64) -> AppResult<()> {
        let host = clip(host, 253).to_ascii_lowercase();
        if host.is_empty() {
            return Ok(());
        }
        let connection = self.lock();
        connection.run(CREATE_IDENTITIES_SQL, [])?;
        connection.run(
            "INSERT INTO pull_request_host_identities (host, identity)
             VALUES (?1, ?2)
             ON CONFLICT(host) DO UPDATE SET identity = excluded.identity",
            params![host, identity.to_string()],
        )?;
        self.record_write();
        Ok(())
    }
}
