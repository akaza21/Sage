use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use rusqlite::{OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::{
    chat_search_index::{ChatSearchIndex, IndexedChatItem},
    database::Database,
    error::SqliteResultExt,
};

use super::{ChatRow, decode_primary_text, ensure_deadline, map_deadline, snippet};

const MAX_FTS_CANDIDATES: usize = 512;

const COLD_START_ITEMS_SQL: &str =
    "SELECT rowid, id, chat_id, session_id, turn_id, created_at, ordinal, payload_json, updated_at
     FROM items INDEXED BY idx_items_owner
     WHERE project_id=?1
       AND origin='primary' AND kind IN ('text', 'userPrompt')
     ORDER BY rowid ASC";
const EDITED_ITEMS_SQL: &str =
    "SELECT rowid, id, chat_id, session_id, turn_id, created_at, ordinal, payload_json, updated_at
     FROM items INDEXED BY idx_items_project_updated
     WHERE project_id=?1 AND rowid <= ?2 AND updated_at > ?3
       AND origin='primary' AND kind IN ('text', 'userPrompt')";
const CREATED_ITEMS_SQL: &str =
    "SELECT rowid, id, chat_id, session_id, turn_id, created_at, ordinal, payload_json, updated_at
     FROM items NOT INDEXED
     WHERE rowid > ?2 AND project_id=?1
       AND origin='primary' AND kind IN ('text', 'userPrompt')
     ORDER BY rowid ASC";

struct PendingSync<'a> {
    project_id: &'a str,
    last: (i64, i64),
    max_rowid: i64,
    max_updated_at: i64,
    batch: Vec<IndexedChatItem>,
}

impl PendingSync<'_> {
    fn collect(
        &mut self,
        index: &ChatSearchIndex,
        mut rows: rusqlite::Rows<'_>,
        rowid_ordered: bool,
        started: Instant,
        deadline: Duration,
    ) -> AppResult<()> {
        while let Some(row) = map_deadline(rows.next(), started, deadline)? {
            let rowid: i64 = row.get(0).db()?;
            let chat_id: String = row.get(2).db()?;
            let payload: String = row.get(7).db()?;
            self.max_rowid = self.max_rowid.max(rowid);
            self.max_updated_at = self.max_updated_at.max(row.get(8).db()?);
            let Some(text) = decode_primary_text(&payload) else {
                tracing::warn!(chat_id = %chat_id, "Chat search skipped undecodable primary text payload");
                continue;
            };
            self.batch.push(IndexedChatItem {
                item_id: row.get(1).db()?,
                project_id: self.project_id.to_owned(),
                chat_id,
                session_id: row.get(3).db()?,
                turn_id: row.get(4).db()?,
                created_at: row.get(5).db()?,
                ordinal: row.get(6).db()?,
                content: text,
            });
            if self.batch.len() >= 512 {
                let rowid = if rowid_ordered {
                    self.max_rowid
                } else {
                    self.last.0
                };
                index.upsert_batch(self.project_id, rowid, self.last.1, &self.batch)?;
                self.batch.clear();
            }
        }
        Ok(())
    }
}

fn sync_fts_index(
    database: &Database,
    connection: &rusqlite::Connection,
    project_id: &str,
    started: Instant,
    deadline: Duration,
) -> AppResult<()> {
    let index = database.chat_search_index();
    let (last_rowid, last_updated_at) = index.watermark(project_id)?;
    let mut pending = PendingSync {
        project_id,
        last: (last_rowid, last_updated_at),
        max_rowid: last_rowid,
        max_updated_at: last_updated_at,
        batch: Vec::new(),
    };
    if last_rowid <= 0 {
        let mut initial = connection.prepare(COLD_START_ITEMS_SQL).db()?;
        let rows = initial.query(params![project_id]).db()?;
        pending.collect(index, rows, true, started, deadline)?;
    } else {
        let mut edited = connection.prepare(EDITED_ITEMS_SQL).db()?;
        let rows = edited
            .query(params![project_id, last_rowid, last_updated_at])
            .db()?;
        pending.collect(index, rows, false, started, deadline)?;
        let mut created = connection.prepare(CREATED_ITEMS_SQL).db()?;
        let rows = created.query(params![project_id, last_rowid]).db()?;
        pending.collect(index, rows, true, started, deadline)?;
    }
    if !pending.batch.is_empty()
        || pending.max_rowid != last_rowid
        || pending.max_updated_at != last_updated_at
    {
        index.upsert_batch(
            project_id,
            pending.max_rowid,
            pending.max_updated_at,
            &pending.batch,
        )?;
    }
    Ok(())
}

pub(super) fn load_fts_matches(
    database: &Database,
    connection: &rusqlite::Connection,
    project_id: &str,
    query: &str,
    chats: &mut Vec<ChatRow>,
    started: Instant,
    deadline: Duration,
) -> AppResult<()> {
    sync_fts_index(database, connection, project_id, started, deadline)?;
    ensure_deadline(started, deadline)?;
    let hits = database
        .chat_search_index()
        .query(project_id, query, MAX_FTS_CANDIDATES)?;
    if hits.is_empty() {
        return Ok(());
    }
    let mut by_id = chats
        .iter()
        .enumerate()
        .map(|(index, chat)| (chat.id.clone(), index))
        .collect::<HashMap<_, _>>();
    let mut welcome_turns: HashMap<String, Option<String>> = HashMap::new();
    let mut invisible_turns: HashSet<(String, String)> = HashSet::new();
    let mut visible_turns: HashSet<(String, String)> = HashSet::new();
    for hit in hits {
        if let Some(&index) = by_id.get(&hit.chat_id)
            && chats[index].snippet.is_some()
        {
            continue;
        }
        let Some(position) = hit.content.find(query) else {
            continue;
        };
        let welcome = if let Some(cached) = welcome_turns.get(&hit.chat_id) {
            cached.as_deref()
        } else {
            let found = map_deadline(
                sage_acp_store::store::legacy_welcome::turn_id(connection, &hit.chat_id),
                started,
                deadline,
            )?;
            welcome_turns.insert(hit.chat_id.clone(), found);
            welcome_turns
                .get(&hit.chat_id)
                .and_then(|value| value.as_deref())
        };
        if welcome == Some(hit.turn_id.as_str()) {
            continue;
        }
        let turn_key = (hit.session_id.clone(), hit.turn_id.clone());
        if invisible_turns.contains(&turn_key) {
            continue;
        }
        if !visible_turns.contains(&turn_key) {
            let is_visible: bool = connection
                .query_row(
                    concat!(
                        "SELECT EXISTS(SELECT 1 FROM turns t WHERE t.session_id=?1 AND t.id=?2 AND ",
                        sage_acp_store::store::turn_undo::visible_turn!("t.session_id", "t.id"),
                        ")"
                    ),
                    params![&hit.session_id, &hit.turn_id],
                    |row| row.get(0),
                )
                .db()?;
            if is_visible {
                visible_turns.insert(turn_key);
            } else {
                invisible_turns.insert(turn_key);
                continue;
            }
        }
        let match_snippet = snippet(&hit.content, position);
        if let Some(&index) = by_id.get(&hit.chat_id) {
            chats[index].snippet = Some(match_snippet);
            continue;
        }
        let chat_meta: Option<(String, bool, i64, i64)> = connection
            .query_row(
                "SELECT c.title,EXISTS(
                   SELECT 1 FROM chat_tabs a WHERE a.project_id=c.project_id AND a.chat_id=c.id
                 ),c.updated_at,c.ordinal
                 FROM chats c
                 WHERE c.project_id=?1 AND c.id=?2
                   AND c.id NOT IN (SELECT id FROM workbench_tabs WHERE json_extract(metadata_json,'$.ephemeral')=1)",
                params![project_id, &hit.chat_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()
            .db()?;
        if let Some((title, attached, updated_at, ordinal)) = chat_meta {
            let index = chats.len();
            by_id.insert(hit.chat_id.clone(), index);
            chats.push(ChatRow {
                id: hit.chat_id,
                matched_title: title.contains(query),
                title,
                attached,
                snippet: Some(match_snippet),
                updated_at,
                ordinal,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use sha2::{Digest, Sha256};

    use super::*;
    use crate::project_registry::create::ProjectCreateStore;
    use crate::session_events::SessionEventStore;
    use crate::workbench::persistence::store::WorkbenchStore;

    fn plan(connection: &rusqlite::Connection, sql: &str, bound: usize) -> Vec<String> {
        let mut statement = connection
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap();
        let values: [&dyn rusqlite::ToSql; 3] = [&"project", &10_i64, &10_i64];
        statement
            .query_map(&values[..bound], |row| row.get::<_, String>(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn sync_queries_use_indexed_range_scans_instead_of_full_item_scans() {
        let database = crate::test_db::open_database(Path::new(":memory:")).unwrap();
        let connection = database.connection();
        let cold = plan(&connection, COLD_START_ITEMS_SQL, 1);
        let edited = plan(&connection, EDITED_ITEMS_SQL, 3);
        let created = plan(&connection, CREATED_ITEMS_SQL, 2);

        assert!(
            cold.iter()
                .any(|step| step.contains("USING INDEX idx_items_owner (project_id=?)")),
            "{cold:?}"
        );
        assert!(
            edited.iter().any(|step| step
                .contains("USING INDEX idx_items_project_updated (project_id=? AND updated_at>?)")),
            "{edited:?}"
        );
        assert!(
            !edited.iter().any(|step| step.contains("idx_items_owner")),
            "{edited:?}"
        );
        assert!(
            created
                .iter()
                .any(|step| step.contains("USING INTEGER PRIMARY KEY (rowid>?)")),
            "{created:?}"
        );
        for step in cold.iter().chain(&edited).chain(&created) {
            assert!(!step.starts_with("SCAN items"), "{step}");
        }
    }

    #[test]
    fn incremental_sync_indexes_items_edited_after_the_watermark() {
        let root = std::env::temp_dir().join(format!("sage-fts-edit-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let database = crate::test_db::open_database(Path::new(":memory:")).unwrap();
        let project = database.create_project_with_chat(&root).unwrap();
        let chat_id = database
            .bootstrap_snapshot()
            .unwrap()
            .active_tab_id
            .unwrap();
        database
            .append_simulator_turn(&chat_id, "prompt", "answer")
            .unwrap();
        let payload = |text: &str| {
            let json =
                serde_json::json!({ "kind": "text", "payload": { "text": text } }).to_string();
            let digest = format!("{:x}", Sha256::digest(json.as_bytes()));
            (json.len() as i64, digest, json)
        };
        let (bytes, digest, json) = payload("first draft wording");
        database
            .connection()
            .execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
                   origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,revision,
                   created_at,updated_at)
                 SELECT 'streaming-item',project_id,chat_id,session_id,turn_id,runtime_epoch,
                   MAX(ordinal)+1,'primary','text','streaming',?2,?3,?4,0,MAX(updated_at),MAX(updated_at)
                 FROM items WHERE chat_id=?1",
                rusqlite::params![chat_id, json, bytes, digest],
            )
            .unwrap();
        let search = |query: &str| {
            crate::chat::search::search_project_chats(
                &database,
                &crate::chat::search::ProjectChatSearchRequest {
                    project_id: project.id.clone(),
                    project_generation: 0,
                    expected_transition_epoch: 0,
                    query: query.into(),
                },
            )
            .unwrap()
            .results
        };
        assert_eq!(search("first draft").len(), 1);

        let (bytes, digest, json) = payload("final edited wording");
        database
            .connection()
            .execute(
                "UPDATE items SET payload_json=?1,payload_bytes=?2,payload_digest=?3,
                   revision=revision+1,updated_at=updated_at+10000
                 WHERE id='streaming-item'",
                rusqlite::params![json, bytes, digest],
            )
            .unwrap();

        let edited = search("final edited");
        assert_eq!(edited.len(), 1);
        assert_eq!(edited[0].snippet.as_deref(), Some("final edited wording"));
        assert!(search("first draft").is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}
