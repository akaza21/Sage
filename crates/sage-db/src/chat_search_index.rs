use std::{collections::HashMap, path::Path, sync::Mutex};

use rusqlite::{Connection, params};
use sage_core::error::AppResult;
use sage_core::sync::lock;

use crate::error::SqliteResultExt;
use crate::query::Query;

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

const MAX_KEPT_ROWS: usize = 512;

#[derive(Debug, Default)]
struct LastPhrase {
    phrase: String,
    newest_rows: HashMap<String, Vec<i64>>,
}

#[derive(Debug)]
pub struct ChatSearchIndex {
    connection: Mutex<Connection>,
    last_phrase: Mutex<LastPhrase>,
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
            last_phrase: Mutex::default(),
            is_disk,
        })
    }

    pub fn watermark(&self, project_id: &str) -> AppResult<(i64, i64)> {
        let conn = self.lock();
        Ok(conn
            .maybe(
                "SELECT max_rowid, max_updated_at FROM chat_search_watermarks WHERE project_id=?1",
                [project_id],
                |row| row.try_into(),
            )?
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
        tx.run(
            "INSERT INTO chat_search_watermarks(project_id, max_rowid, max_updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(project_id) DO UPDATE SET
               max_rowid=MAX(chat_search_watermarks.max_rowid, excluded.max_rowid),
               max_updated_at=MAX(chat_search_watermarks.max_updated_at, excluded.max_updated_at)",
            params![project_id, max_rowid, max_updated_at],
        )?;
        tx.commit().db()?;
        if !entries.is_empty() {
            self.forget_last_phrase();
        }
        Ok(())
    }

    pub fn upsert_item(&self, entry: &IndexedChatItem) -> AppResult<()> {
        let conn = self.lock();
        conn.run(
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
        )?;
        self.forget_last_phrase();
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
            let rows = self.newest_rows(&conn, project_id, fts5_literal_phrase(query))?;
            let mut stmt = conn
                .prepare_cached(
                    "SELECT chat_id, session_id, turn_id, content
                     FROM chat_search_items
                     WHERE rowid IN (SELECT value FROM json_each(?1))
                     ORDER BY created_at DESC, ordinal DESC, item_id ASC
                     LIMIT ?2",
                )
                .db()?;
            let rows = stmt
                .query_map(params![format!("{rows:?}"), limit_i64], |row| {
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

    fn newest_rows(
        &self,
        conn: &Connection,
        project_id: &str,
        phrase: String,
    ) -> AppResult<Vec<i64>> {
        let mut last = lock(&self.last_phrase);
        if last.phrase != phrase {
            let mut newest_rows: HashMap<String, Vec<i64>> = HashMap::new();
            let mut stmt = conn
                .prepare_cached(
                    "SELECT f.rowid, i.project_id
                     FROM chat_search_fts f
                     JOIN chat_search_items i ON i.rowid = f.rowid
                     WHERE chat_search_fts MATCH ?1
                     ORDER BY f.rowid DESC",
                )
                .db()?;
            let mut found = stmt.query([&phrase]).db()?;
            while let Some(row) = found.next().db()? {
                let project = row
                    .get_ref(1)
                    .db()?
                    .as_str()
                    .map_err(rusqlite::Error::from)
                    .db()?;
                if !newest_rows.contains_key(project) {
                    newest_rows.insert(project.to_owned(), Vec::new());
                }
                if let Some(rows) = newest_rows.get_mut(project)
                    && rows.len() < MAX_KEPT_ROWS
                {
                    rows.push(row.get(0).db()?);
                }
            }
            *last = LastPhrase {
                phrase,
                newest_rows,
            };
        }
        Ok(last
            .newest_rows
            .get(project_id)
            .cloned()
            .unwrap_or_default())
    }

    fn forget_last_phrase(&self) {
        *lock(&self.last_phrase) = LastPhrase::default();
    }

    pub fn delete_chat(&self, project_id: &str, chat_id: &str) -> AppResult<usize> {
        let conn = self.lock();
        let removed = conn.run(
            "DELETE FROM chat_search_items WHERE project_id = ?1 AND chat_id = ?2",
            params![project_id, chat_id],
        )?;
        self.forget_last_phrase();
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
        lock(&self.connection)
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
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_finds_literal_text_among_many_chats_until_its_chat_is_deleted() {
        let item = |ordinal: i64, chat: &str, content: &str| IndexedChatItem {
            item_id: format!("item-{ordinal}"),
            project_id: "p1".into(),
            chat_id: chat.into(),
            session_id: "s1".into(),
            turn_id: format!("turn-{ordinal}"),
            created_at: ordinal,
            ordinal,
            content: content.into(),
        };
        let mut entries: Vec<_> = (0..5_000)
            .map(|ordinal| item(ordinal, "routine", "a routine reply"))
            .collect();
        let needle = "contains 100%_literal Ω and \"quoted\" text";
        entries.push(item(5_000, "special", needle));
        let index = ChatSearchIndex::open_for_database_path(Path::new(":memory:")).unwrap();
        index.upsert_batch("p1", 5_001, 9_999, &entries).unwrap();

        let queries = ["%_literal Ω", "\"quoted\"", "Ω"];
        for query in queries {
            let hits = index.query("p1", query, 64).unwrap();
            assert_eq!(hits.len(), 1, "{query}");
            assert_eq!(hits[0].chat_id, "special", "{query}");
        }
        assert_eq!(index.delete_chat("p1", "special").unwrap(), 1);
        for query in queries {
            assert!(index.query("p1", query, 64).unwrap().is_empty(), "{query}");
        }
        let newest = index.query("p1", "routine reply", 3).unwrap();
        let newest: Vec<_> = newest.iter().map(|hit| hit.turn_id.as_str()).collect();
        assert_eq!(newest, ["turn-4999", "turn-4998", "turn-4997"]);
    }
}
