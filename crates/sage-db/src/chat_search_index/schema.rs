//! Schema initialization and batch upsert helpers for `chat-search.db`.

use rusqlite::{Connection, Transaction, params};
use sage_core::error::AppResult;

use crate::columns::add_column;
use crate::error::SqliteResultExt;
use crate::query::Query;

use super::IndexedChatItem;

pub(super) fn upsert_entries_in_tx(
    tx: &Transaction<'_>,
    entries: &[IndexedChatItem],
) -> AppResult<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let mut stmt = tx
        .prepare_cached(
            "INSERT INTO chat_search_items(
               item_id, project_id, chat_id, session_id, turn_id,
               created_at, ordinal, content
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(item_id) DO UPDATE SET
               project_id = excluded.project_id,
               chat_id = excluded.chat_id,
               content = excluded.content,
               created_at = excluded.created_at,
               ordinal = excluded.ordinal
             WHERE chat_search_items.content <> excluded.content
                OR chat_search_items.project_id <> excluded.project_id",
        )
        .db()?;
    for entry in entries {
        stmt.execute(params![
            entry.item_id,
            entry.project_id,
            entry.chat_id,
            entry.session_id,
            entry.turn_id,
            entry.created_at,
            entry.ordinal,
            entry.content,
        ])
        .db()?;
    }
    Ok(())
}

pub(super) fn init_schema(connection: &Connection) -> AppResult<()> {
    connection.script(
        "CREATE TABLE IF NOT EXISTS chat_search_items (
               item_id TEXT PRIMARY KEY,
               project_id TEXT NOT NULL,
               chat_id TEXT NOT NULL,
               session_id TEXT NOT NULL,
               turn_id TEXT NOT NULL,
               created_at INTEGER NOT NULL,
               ordinal INTEGER NOT NULL,
               content TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_chat_search_items_project
               ON chat_search_items(project_id, created_at DESC, ordinal DESC, item_id ASC);
             CREATE INDEX IF NOT EXISTS idx_chat_search_items_chat
               ON chat_search_items(project_id, chat_id);
             CREATE VIRTUAL TABLE IF NOT EXISTS chat_search_fts USING fts5(
               content,
               content='chat_search_items',
               content_rowid='rowid',
               tokenize='trigram'
             );
             CREATE TRIGGER IF NOT EXISTS chat_search_items_ai
               AFTER INSERT ON chat_search_items BEGIN
                 INSERT INTO chat_search_fts(rowid, content) VALUES (new.rowid, new.content);
               END;
             CREATE TRIGGER IF NOT EXISTS chat_search_items_ad
               AFTER DELETE ON chat_search_items BEGIN
                 INSERT INTO chat_search_fts(chat_search_fts, rowid, content)
                   VALUES ('delete', old.rowid, old.content);
               END;
             CREATE TRIGGER IF NOT EXISTS chat_search_items_au
               AFTER UPDATE ON chat_search_items BEGIN
                 INSERT INTO chat_search_fts(chat_search_fts, rowid, content)
                   VALUES ('delete', old.rowid, old.content);
                 INSERT INTO chat_search_fts(rowid, content) VALUES (new.rowid, new.content);
               END;
             CREATE TABLE IF NOT EXISTS chat_search_watermarks (
               project_id TEXT PRIMARY KEY,
               max_rowid INTEGER NOT NULL,
               max_updated_at INTEGER NOT NULL
             );",
    )?;
    add_column(
        connection,
        "chat_search_watermarks",
        "max_edited_rowid",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column(
        connection,
        "chat_search_watermarks",
        "complete",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    add_column(
        connection,
        "chat_search_watermarks",
        "indexed_epoch",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    Ok(())
}
