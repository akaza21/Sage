//! Schema creation, backup-before-migrate, and one-time legacy `chat_pull_requests`
//! data migration for normalized pull-request persistence.

use std::path::Path;

use rusqlite::{Connection, OptionalExtension};
use sage_core::error::AppResult;
use sage_db::error::SqliteResultExt;

const LEGACY_TABLE: &str = "chat_pull_requests";
const BACKUP_SUFFIX: &str = "pre-pull-request-links.bak";

/// Copies `settings.db` aside before the legacy `chat_pull_requests` table is
/// moved and dropped. Returns whether the data move may run: true when there
/// is nothing to move or a backup exists. An in-memory store needs none.
pub(in super::super) fn backup_before_migrate(
    connection: &Connection,
    path: &Path,
) -> AppResult<bool> {
    if !table_exists(connection, LEGACY_TABLE)? {
        return Ok(true);
    }
    let Some(name) = path.file_name().filter(|_| path != Path::new(":memory:")) else {
        return Ok(true);
    };
    let mut backup_name = name.to_os_string();
    backup_name.push(".");
    backup_name.push(BACKUP_SUFFIX);
    let backup = path.with_file_name(backup_name);
    if backup.exists() {
        return Ok(true);
    }
    let Some(target) = backup.to_str() else {
        return Ok(false);
    };
    match connection.execute("VACUUM INTO ?1", [target]) {
        Ok(_) => Ok(true),
        Err(error) => {
            tracing::warn!(%error, "settings backup failed; pull request links not migrated");
            let _ = std::fs::remove_file(&backup);
            Ok(false)
        }
    }
}

pub(in super::super) fn migrate(connection: &Connection, legacy_backed_up: bool) -> AppResult<()> {
    connection
        .execute_batch(
            "CREATE TABLE IF NOT EXISTS pull_requests (
               host TEXT NOT NULL,
               repo TEXT NOT NULL,
               number INTEGER NOT NULL CHECK (number > 0),
               url TEXT NOT NULL,
               title TEXT,
               state TEXT NOT NULL
                 CHECK (state IN ('open','draft','merged','closed','notFound','unknown')),
               head_ref TEXT,
               base_ref TEXT,
               author TEXT,
               body_preview TEXT
                 CHECK (body_preview IS NULL OR length(CAST(body_preview AS BLOB)) <= 512),
               merged_at_ms INTEGER,
               closed_at_ms INTEGER,
               updated_at_ms INTEGER,
               last_error TEXT
                 CHECK (last_error IS NULL OR length(CAST(last_error AS BLOB)) <= 256),
               fetched_at_ms INTEGER,
               PRIMARY KEY (host, repo, number)
             ) STRICT;
             CREATE TABLE IF NOT EXISTS chat_pull_request_links (
               chat_id TEXT NOT NULL,
               host TEXT NOT NULL,
               repo TEXT NOT NULL,
               number INTEGER NOT NULL,
               linked_at_ms INTEGER NOT NULL,
               PRIMARY KEY (chat_id, host, repo, number),
               FOREIGN KEY (host, repo, number)
                 REFERENCES pull_requests(host, repo, number) ON DELETE CASCADE
             ) STRICT;
             CREATE INDEX IF NOT EXISTS idx_chat_pull_request_links_pr
               ON chat_pull_request_links(host, repo, number);",
        )
        .db()?;
    if legacy_backed_up && table_exists(connection, LEGACY_TABLE)? {
        // Keep one row per pull request: a known state beats `unknown`, then the newest.
        connection
            .execute_batch(
                "INSERT OR IGNORE INTO pull_requests (
                   host, repo, number, url, title, state, head_ref, base_ref, author,
                   body_preview, fetched_at_ms
                 )
                 SELECT 'github.com', repo, number, url, title,
                   CASE WHEN state IN ('open','draft','merged','closed') THEN state ELSE 'unknown' END,
                   head_ref, base_ref, author,
                   CASE WHEN length(CAST(body_preview AS BLOB)) <= 512 THEN body_preview END,
                   fetched_at_ms
                 FROM (
                   SELECT *, ROW_NUMBER() OVER (
                     PARTITION BY repo, number
                     ORDER BY (state != 'unknown') DESC, updated_at_ms DESC
                   ) AS rank
                   FROM chat_pull_requests WHERE number > 0
                 ) WHERE rank = 1;
                 INSERT OR IGNORE INTO chat_pull_request_links (chat_id, host, repo, number, linked_at_ms)
                   SELECT chat_id, 'github.com', repo, number, updated_at_ms
                   FROM chat_pull_requests WHERE number > 0;
                 DROP TABLE chat_pull_requests;",
            )
            .db()?;
    }
    Ok(())
}

fn table_exists(connection: &Connection, table: &str) -> AppResult<bool> {
    connection
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |_| Ok(()),
        )
        .optional()
        .db()
        .map(|row| row.is_some())
}
