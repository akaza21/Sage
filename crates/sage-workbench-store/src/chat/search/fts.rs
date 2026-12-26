use std::collections::{HashMap, hash_map::Entry};

use rusqlite::params;
use sage_core::error::AppResult;
use sage_db::{
    chat_search_index::{ChatSearchIndex, IndexedChatItem},
    database::Database,
    error::SqliteResultExt,
    query::Query,
};

use super::{CHATS, Deadline, FoundChat, decode_primary_text, snippet};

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
const HAS_CREATED_ITEMS_SQL: &str = "SELECT EXISTS(SELECT 1 FROM items INDEXED BY idx_items_owner
     WHERE project_id=?1 AND rowid > ?2
       AND origin='primary' AND kind IN ('text', 'userPrompt'))";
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
        deadline: Deadline,
    ) -> AppResult<()> {
        while let Some(row) = deadline.read(rows.next())? {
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
    deadline: Deadline,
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
        pending.collect(index, rows, true, deadline)?;
    } else {
        let is_first_reading_done = last_updated_at > 0;
        if is_first_reading_done {
            let mut edited = connection.prepare(EDITED_ITEMS_SQL).db()?;
            let rows = edited
                .query(params![project_id, last_rowid, last_updated_at])
                .db()?;
            pending.collect(index, rows, false, deadline)?;
        }
        if connection.value(HAS_CREATED_ITEMS_SQL, params![project_id, last_rowid])? {
            let mut created = connection.prepare(CREATED_ITEMS_SQL).db()?;
            let rows = created.query(params![project_id, last_rowid]).db()?;
            pending.collect(index, rows, true, deadline)?;
        }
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

pub(super) fn add_text_matches(
    database: &Database,
    connection: &rusqlite::Connection,
    project_id: &str,
    query: &str,
    found: &mut Vec<FoundChat>,
    deadline: Deadline,
) -> AppResult<()> {
    let synced = sync_fts_index(database, connection, project_id, deadline);
    deadline.check()?;
    let hits = database
        .chat_search_index()
        .query(project_id, query, MAX_FTS_CANDIDATES)?;
    let needle = query.to_lowercase();
    let mut by_id: HashMap<String, usize> = found
        .iter()
        .enumerate()
        .map(|(index, found)| (found.chat.chat_id.clone(), index))
        .collect();
    let mut welcome_turns: HashMap<String, Option<String>> = HashMap::new();
    let mut visible_turns: HashMap<(String, String), bool> = HashMap::new();
    for hit in hits {
        let known = by_id.get(&hit.chat_id).copied();
        if known.is_some_and(|index| found[index].chat.snippet.is_some()) {
            continue;
        }
        let Some(position) = hit.content.to_lowercase().find(&needle) else {
            continue;
        };
        let welcome = match welcome_turns.entry(hit.chat_id.clone()) {
            Entry::Occupied(turn) => turn.into_mut(),
            Entry::Vacant(turn) => turn.insert(deadline.read(
                sage_acp_store::legacy_welcome_turn_id(connection, &hit.chat_id),
            )?),
        };
        if welcome.as_ref() == Some(&hit.turn_id) {
            continue;
        }
        let visible = match visible_turns.entry((hit.session_id, hit.turn_id)) {
            Entry::Occupied(turn) => *turn.get(),
            Entry::Vacant(turn) => {
                let visible = connection.value(
                    concat!(
                        "SELECT EXISTS(SELECT 1 FROM turns t WHERE t.session_id=?1 AND t.id=?2 AND ",
                        sage_acp_store::visible_turn!("t.session_id", "t.id"),
                        ")"
                    ),
                    params![turn.key().0, turn.key().1],
                )?;
                *turn.insert(visible)
            }
        };
        if !visible {
            continue;
        }
        let index = if let Some(index) = known {
            index
        } else {
            let chat = connection.maybe(
                &format!("{CHATS} AND c.id=?2"),
                [project_id, &hit.chat_id],
                |row| FoundChat::read(row, &needle),
            )?;
            let Some(chat) = chat else { continue };
            found.push(chat);
            by_id.insert(hit.chat_id, found.len() - 1);
            found.len() - 1
        };
        found[index].chat.snippet = Some(snippet(&hit.content, position));
    }
    synced
}
