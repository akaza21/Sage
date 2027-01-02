//! Schema creation, backup-before-migrate, and one-time legacy `chat_pull_requests`
//! data migration for normalized pull-request persistence.

use std::path::Path;

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::query::Query;

use super::super::backup::{backup_once, table_sql};

const LEGACY_TABLE: &str = "chat_pull_requests";
const BACKUP_SUFFIX: &str = "pre-pull-request-links.bak";

pub(in super::super) fn needs_upgrade(connection: &Connection) -> AppResult<bool> {
    Ok(table_sql(connection, LEGACY_TABLE)?.is_some())
}

/// Copies `settings.db` aside before the legacy `chat_pull_requests` table is
/// moved and dropped. Returns whether the data move may run: true when there
/// is nothing to move or a backup exists. An in-memory store needs none.
pub(in super::super) fn backup_before_migrate(
    connection: &Connection,
    path: &Path,
) -> AppResult<bool> {
    Ok(table_sql(connection, LEGACY_TABLE)?.is_none()
        || backup_once(connection, path, BACKUP_SUFFIX))
}

pub(in super::super) fn migrate(connection: &Connection, legacy_backed_up: bool) -> AppResult<()> {
    connection.script(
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
               checks_passed INTEGER,
               checks_failed INTEGER,
               checks_running INTEGER,
               review TEXT,
               additions INTEGER,
               deletions INTEGER,
               changed_files INTEGER,
               mergeable TEXT,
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
    )?;
    if legacy_backed_up && table_sql(connection, LEGACY_TABLE)?.is_some() {
        // Keep one row per pull request: a known state beats `unknown`, then the newest.
        connection
            .script(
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
            )?;
    }
    let cols: Vec<String> =
        connection.values("SELECT name FROM pragma_table_info('pull_requests')", [])?;
    for (col, ty) in [
        ("checks_passed", "INTEGER"),
        ("checks_failed", "INTEGER"),
        ("checks_running", "INTEGER"),
        ("review", "TEXT"),
        ("additions", "INTEGER"),
        ("deletions", "INTEGER"),
        ("changed_files", "INTEGER"),
        ("mergeable", "TEXT"),
    ] {
        if !cols.iter().any(|existing| existing == col) {
            connection.script(&format!("ALTER TABLE pull_requests ADD COLUMN {col} {ty};"))?;
        }
    }
    Ok(())
}
