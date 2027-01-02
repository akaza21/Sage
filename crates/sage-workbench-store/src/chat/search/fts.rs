use std::collections::{HashMap, HashSet};

use rusqlite::Connection;
use sage_core::error::AppResult;
use sage_db::{
    chat_search_index::ChatSearchHit, database::Database, error::SqliteResultExt, query::Query,
};

use super::catchup::reconcile_foreground_tail;
use super::{CHATS, Deadline, FoundChat, SearchedTexts, snippet};

const MAX_FTS_CANDIDATES: usize = 512;

pub(super) fn add_text_matches(
    database: &Database,
    connection: &Connection,
    project_id: &str,
    query: &str,
    found: &mut Vec<FoundChat>,
    deadline: Deadline<'_>,
) -> AppResult<SearchedTexts> {
    let up_to_date = reconcile_foreground_tail(database, connection, project_id, deadline)?;
    deadline.check()?;
    let hits = database.chat_search_index().query_cancellable(
        project_id,
        query,
        MAX_FTS_CANDIDATES,
        deadline.cancel,
    )?;
    apply_verified_hits(connection, project_id, query, hits, found, deadline)?;
    Ok(if up_to_date {
        SearchedTexts::All
    } else {
        SearchedTexts::Indexing
    })
}

fn apply_verified_hits(
    connection: &Connection,
    project_id: &str,
    query: &str,
    hits: Vec<ChatSearchHit>,
    found: &mut Vec<FoundChat>,
    deadline: Deadline<'_>,
) -> AppResult<()> {
    let needle = query.to_lowercase();
    let mut by_id: HashMap<String, usize> = found
        .iter()
        .enumerate()
        .map(|(index, found)| (found.chat.chat_id.clone(), index))
        .collect();

    let candidates: Vec<(ChatSearchHit, usize)> = hits
        .into_iter()
        .filter_map(|hit| {
            let known = by_id.get(&hit.chat_id).copied();
            if known.is_some_and(|index| found[index].chat.snippet.is_some()) {
                return None;
            }
            let position = hit.content.to_lowercase().find(&needle)?;
            Some((hit, position))
        })
        .collect();
    if candidates.is_empty() {
        return Ok(());
    }

    let unique_chats: Vec<&str> = {
        let mut seen = HashSet::with_capacity(candidates.len());
        candidates
            .iter()
            .filter_map(|(hit, _)| {
                seen.insert(hit.chat_id.as_str())
                    .then_some(hit.chat_id.as_str())
            })
            .collect()
    };
    let welcome_turns = deadline.read(sage_acp_store::legacy_welcome_turn_ids_in(
        connection,
        &unique_chats,
    ))?;
    let visible_turns = load_visible_turns_batch(connection, &candidates, deadline)?;

    for (hit, position) in candidates {
        let known = by_id.get(&hit.chat_id).copied();
        if known.is_some_and(|index| found[index].chat.snippet.is_some()) {
            continue;
        }
        if welcome_turns.get(&hit.chat_id) == Some(&hit.turn_id) {
            continue;
        }
        if !visible_turns.contains(&(hit.session_id, hit.turn_id)) {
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
    Ok(())
}

fn load_visible_turns_batch(
    connection: &Connection,
    candidates: &[(ChatSearchHit, usize)],
    deadline: Deadline<'_>,
) -> AppResult<HashSet<(String, String)>> {
    let mut pairs: Vec<(&str, &str)> = Vec::with_capacity(candidates.len());
    let mut seen = HashSet::with_capacity(candidates.len());
    for (hit, _) in candidates {
        let key = (hit.session_id.as_str(), hit.turn_id.as_str());
        if seen.insert(key) {
            pairs.push(key);
        }
    }
    if pairs.is_empty() {
        return Ok(HashSet::new());
    }
    let pairs_json = serde_json::json!(pairs).to_string();
    let mut stmt = connection
        .prepare_cached(concat!(
            "WITH req(session_id, turn_id) AS (
               SELECT json_extract(value, '$[0]'), json_extract(value, '$[1]')
               FROM json_each(?1)
             )
             SELECT t.session_id, t.id
             FROM req r
             JOIN turns t ON t.session_id = r.session_id AND t.id = r.turn_id
             WHERE ",
            sage_acp_store::visible_turn!("t.session_id", "t.id")
        ))
        .db()?;
    let mut rows = stmt.query([pairs_json]).db()?;
    let mut visible = HashSet::with_capacity(pairs.len());
    while let Some(row) = deadline.read(rows.next())? {
        visible.insert((row.get::<_, String>(0).db()?, row.get::<_, String>(1).db()?));
    }
    Ok(visible)
}
