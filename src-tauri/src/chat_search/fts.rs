use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use rusqlite::{OptionalExtension, params};
use sage_core::error::AppResult;
use sage_db::{chat_search_index::IndexedChatItem, database::Database, error::SqliteResultExt};

use super::{ChatRow, decode_primary_text, ensure_deadline, map_deadline, snippet};

const MAX_FTS_CANDIDATES: usize = 512;

fn sync_fts_index(
    database: &Database,
    connection: &rusqlite::Connection,
    project_id: &str,
    started: Instant,
    deadline: Duration,
) -> AppResult<()> {
    let index = database.chat_search_index();
    let (last_rowid, last_updated_at) = index.watermark(project_id)?;
    let mut statement = connection
        .prepare(
            "SELECT rowid, id, chat_id, session_id, turn_id, created_at, ordinal, payload_json, updated_at
             FROM items
             WHERE project_id=?1 AND origin='primary' AND kind IN ('text', 'userPrompt')
               AND (rowid > ?2 OR updated_at > ?3)
             ORDER BY rowid ASC",
        )
        .db()?;
    let mut rows = statement
        .query(params![project_id, last_rowid, last_updated_at])
        .db()?;
    let mut max_rowid = last_rowid;
    let mut max_updated_at = last_updated_at;
    let mut batch = Vec::new();
    while let Some(row) = map_deadline(rows.next(), started, deadline)? {
        let rowid: i64 = row.get(0).db()?;
        let item_id: String = row.get(1).db()?;
        let chat_id: String = row.get(2).db()?;
        let session_id: String = row.get(3).db()?;
        let turn_id: String = row.get(4).db()?;
        let created_at: i64 = row.get(5).db()?;
        let ordinal: i64 = row.get(6).db()?;
        let payload: String = row.get(7).db()?;
        let updated_at: i64 = row.get(8).db()?;
        max_rowid = max_rowid.max(rowid);
        max_updated_at = max_updated_at.max(updated_at);
        let Some(text) = decode_primary_text(&payload) else {
            tracing::warn!(chat_id = %chat_id, "Chat search skipped undecodable primary text payload");
            continue;
        };
        batch.push(IndexedChatItem {
            item_id,
            project_id: project_id.to_owned(),
            chat_id,
            session_id,
            turn_id,
            created_at,
            ordinal,
            content: text,
        });
        if batch.len() >= 512 {
            index.upsert_batch(project_id, max_rowid, max_updated_at, &batch)?;
            batch.clear();
        }
    }
    if !batch.is_empty() || max_rowid != last_rowid || max_updated_at != last_updated_at {
        index.upsert_batch(project_id, max_rowid, max_updated_at, &batch)?;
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
