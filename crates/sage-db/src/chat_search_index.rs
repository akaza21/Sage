use std::{path::Path, sync::Mutex};

use rusqlite::{Connection, OptionalExtension, params};
use sage_core::error::AppResult;

use crate::error::SqliteResultExt;

#[derive(Debug, Clone)]
pub struct IndexedChatItem {
    pub item_id: String,
    pub project_id: String,
    pub chat_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub created_at: i64,
    pub ordinal: i64,
    pub content: String,
}

#[derive(Debug, Clone)]
pub struct ChatSearchHit {
    pub chat_id: String,
    pub session_id: String,
    pub turn_id: String,
    pub content: String,
}

#[derive(Debug)]
pub struct ChatSearchIndex {
    connection: Mutex<Connection>,
    is_disk: bool,
}

impl ChatSearchIndex {
    pub fn open_for_database_path(database_path: &Path) -> AppResult<Self> {
        let is_disk = database_path != Path::new(":memory:");
        let connection = if is_disk {
            let sidecar = database_path
                .parent()
                .expect("validated database path")
                .join("chat-search.db");
            let conn = Connection::open(&sidecar).db()?;
            conn.pragma_update(None, "journal_mode", "WAL").db()?;
            conn.pragma_update(None, "synchronous", "NORMAL").db()?;
            conn.pragma_update(None, "busy_timeout", 2_000).db()?;
            conn.pragma_update(None, "cache_size", -512).db()?;
            conn.pragma_update(None, "wal_autocheckpoint", 256).db()?;
            conn.pragma_update(None, "journal_size_limit", 8 * 1024 * 1024)
                .db()?;
            conn
        } else {
            Connection::open_in_memory().db()?
        };
        init_schema(&connection)?;
        Ok(Self {
            connection: Mutex::new(connection),
            is_disk,
        })
    }

    pub fn shrink_memory(&self) {
        if let Ok(conn) = self.connection.try_lock() {
            let _ = conn.execute_batch("PRAGMA shrink_memory;");
        }
    }

    pub fn watermark(&self, project_id: &str) -> AppResult<(i64, i64)> {
        let conn = self.lock();
        Ok(conn
            .query_row(
                "SELECT max_rowid, max_updated_at FROM chat_search_watermarks WHERE project_id=?1",
                [project_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .db()?
            .unwrap_or((0, 0)))
    }

    pub fn upsert_batch(
        &self,
        project_id: &str,
        max_rowid: i64,
        max_updated_at: i64,
        entries: &[IndexedChatItem],
    ) -> AppResult<()> {
        let mut conn = self.lock();
        let tx = conn.transaction().db()?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT INTO chat_search_items(
                       item_id, project_id, chat_id, session_id, turn_id,
                       created_at, ordinal, content
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(item_id) DO UPDATE SET
                       content=excluded.content,
                       created_at=excluded.created_at,
                       ordinal=excluded.ordinal
                     WHERE chat_search_items.content <> excluded.content",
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
        }
        tx.execute(
            "INSERT INTO chat_search_watermarks(project_id, max_rowid, max_updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(project_id) DO UPDATE SET
               max_rowid=MAX(chat_search_watermarks.max_rowid, excluded.max_rowid),
               max_updated_at=MAX(chat_search_watermarks.max_updated_at, excluded.max_updated_at)",
            params![project_id, max_rowid, max_updated_at],
        )
        .db()?;
        tx.commit().db()?;
        Ok(())
    }

    pub fn upsert_item(&self, entry: &IndexedChatItem) -> AppResult<()> {
        let conn = self.lock();
        conn.execute(
            "INSERT INTO chat_search_items(
               item_id, project_id, chat_id, session_id, turn_id,
               created_at, ordinal, content
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(item_id) DO UPDATE SET
               content=excluded.content,
               created_at=excluded.created_at,
               ordinal=excluded.ordinal
             WHERE chat_search_items.content <> excluded.content",
            params![
                entry.item_id,
                entry.project_id,
                entry.chat_id,
                entry.session_id,
                entry.turn_id,
                entry.created_at,
                entry.ordinal,
                entry.content,
            ],
        )
        .db()?;
        Ok(())
    }

    pub fn query(
        &self,
        project_id: &str,
        query: &str,
        limit: usize,
    ) -> AppResult<Vec<ChatSearchHit>> {
        let conn = self.lock();
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        if query.chars().count() >= 3 {
            let phrase = fts5_literal_phrase(query);
            let mut stmt = conn
                .prepare_cached(
                    "SELECT i.chat_id, i.session_id, i.turn_id, i.content
                     FROM chat_search_fts f
                     JOIN chat_search_items i ON i.rowid = f.rowid
                     WHERE chat_search_fts MATCH ?1 AND i.project_id = ?2
                     ORDER BY i.created_at DESC, i.ordinal DESC, i.item_id ASC
                     LIMIT ?3",
                )
                .db()?;
            let rows = stmt
                .query_map(params![phrase, project_id, limit_i64], |row| {
                    Ok(ChatSearchHit {
                        chat_id: row.get(0)?,
                        session_id: row.get(1)?,
                        turn_id: row.get(2)?,
                        content: row.get(3)?,
                    })
                })
                .db()?;
            return rows.collect::<Result<Vec<_>, _>>().db();
        }
        let mut stmt = conn
            .prepare_cached(
                "SELECT chat_id, session_id, turn_id, content
                 FROM chat_search_items
                 WHERE project_id = ?1 AND instr(lower(content), lower(?2)) > 0
                 ORDER BY created_at DESC, ordinal DESC, item_id ASC
                 LIMIT ?3",
            )
            .db()?;
        let rows = stmt
            .query_map(params![project_id, query, limit_i64], |row| {
                Ok(ChatSearchHit {
                    chat_id: row.get(0)?,
                    session_id: row.get(1)?,
                    turn_id: row.get(2)?,
                    content: row.get(3)?,
                })
            })
            .db()?;
        rows.collect::<Result<Vec<_>, _>>().db()
    }

    pub fn delete_chat(&self, project_id: &str, chat_id: &str) -> AppResult<usize> {
        let conn = self.lock();
        let removed = conn
            .execute(
                "DELETE FROM chat_search_items WHERE project_id = ?1 AND chat_id = ?2",
                params![project_id, chat_id],
            )
            .db()?;
        Ok(removed)
    }

    pub fn checkpoint_and_close(&self) {
        if !self.is_disk {
            return;
        }
        let conn = self.lock();
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        let _ = conn.pragma_update(None, "journal_mode", "DELETE");
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.connection
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn fts5_literal_phrase(query: &str) -> String {
    let mut phrase = String::with_capacity(query.len() + 2);
    phrase.push('"');
    for ch in query.chars() {
        if ch == '"' {
            phrase.push('"');
        }
        phrase.push(ch);
    }
    phrase.push('"');
    phrase
}

fn init_schema(connection: &Connection) -> AppResult<()> {
    connection
        .execute_batch(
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
        )
        .db()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts5_trigram_finds_literal_unicode_punctuation_and_scales_to_5000_items() {
        let index = ChatSearchIndex::open_for_database_path(Path::new(":memory:")).unwrap();
        let mut entries = Vec::with_capacity(5_001);
        for i in 0..5_000_i64 {
            entries.push(IndexedChatItem {
                item_id: format!("item-{i}"),
                project_id: "p1".into(),
                chat_id: format!("chat-{}", i % 50),
                session_id: "s1".into(),
                turn_id: format!("turn-{i}"),
                created_at: i,
                ordinal: i,
                content: format!("routine assistant reply number {i} with normal prose"),
            });
        }
        entries.push(IndexedChatItem {
            item_id: "needle-item".into(),
            project_id: "p1".into(),
            chat_id: "chat-special".into(),
            session_id: "s1".into(),
            turn_id: "turn-special".into(),
            created_at: 9_999,
            ordinal: 1,
            content: "contains 100%_literal Ω and \"quoted\" text".into(),
        });
        index.upsert_batch("p1", 5_001, 9_999, &entries).unwrap();

        let started = std::time::Instant::now();
        let hits = index.query("p1", "%_literal Ω", 64).unwrap();
        assert!(started.elapsed().as_millis() < 200);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].chat_id, "chat-special");

        let quoted = index.query("p1", "\"quoted\"", 64).unwrap();
        assert_eq!(quoted.len(), 1);
        assert_eq!(quoted[0].chat_id, "chat-special");

        let short = index.query("p1", "Ω", 64).unwrap();
        assert_eq!(short.len(), 1);
        assert_eq!(short[0].chat_id, "chat-special");

        // Deleting one chat purges its rows from both items and FTS5 while keeping other chats.
        assert_eq!(index.delete_chat("p1", "chat-special").unwrap(), 1);
        assert!(index.query("p1", "%_literal Ω", 64).unwrap().is_empty());
        assert!(index.query("p1", "Ω", 64).unwrap().is_empty());
        assert!(
            !index
                .query("p1", "routine assistant", 8)
                .unwrap()
                .is_empty()
        );
    }
}
