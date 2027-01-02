use rusqlite::{Connection, params};
use sage_acp_protocol::{
    contract::{SageChatId, SageProjectId, SageRootId},
    scheduler::RuntimeOwner,
};
use sage_db::database::Database;

use crate::projection::{ItemContent, ItemProjection, TextRole};
use crate::store::{
    StoreError,
    child_transcript::settled::settle_ended_turn,
    history::load_project_roots,
    item_rows, legacy_welcome,
    projection_decode::{ItemRow, decode_item},
    rows::FromRow,
};

const MAX_CHAT_TURNS: i64 = 500;
const MAX_CHAT_WORK_ITEMS: usize = 2_000;

const VISIBLE_ITEM: &str = crate::store::turn_undo::visible_turn!("i.session_id", "i.turn_id");

pub(in crate::store) const WORK_ITEMS: &str =
    "(kind IN ('fileChangeDiff','collaboration') OR (kind='toolCall'
       AND json_extract(payload_json,'$.payload.category')
         IN ('edit','diff','create','delete','move','subagent')))
     ORDER BY ordinal";

pub(super) type Outcome = (Option<ItemProjection>, Vec<Vec<ItemProjection>>);

/// Loads the bounded outcome detail (newest non-empty result item + up to
/// `MAX_CHAT_WORK_ITEMS` work items grouped by turn) for a single chat on demand
/// using 2 set-based SQL statements (#1397).
pub fn load_thread_outcome(
    database: &Database,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    runs: impl Fn(&RuntimeOwner) -> bool,
) -> Result<Outcome, StoreError> {
    let connection = database.read_connection();
    let roots = load_project_roots(&connection, project_id)?;
    let welcome = legacy_welcome::turn_id(&connection, chat_id.as_str())?;
    load_outcome(
        &connection,
        project_id,
        chat_id,
        welcome.as_deref().unwrap_or_default(),
        &roots,
        &runs,
    )
}

/// 2-statement bounded outcome query replacing the former up-to-1,000-query
/// per-turn loop (#1397):
/// - Statement 1 streams primary `text`/`error` items across the newest
///   `MAX_CHAT_TURNS` visible turns and stops after decoding the first result.
/// - Statement 2 streams `WORK_ITEMS` across the same newest visible turns,
///   stopping at `MAX_CHAT_WORK_ITEMS` and settling ended turns once per group.
pub(super) fn load_outcome(
    connection: &Connection,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    welcome_turn: &str,
    roots: &[SageRootId],
    runs: &impl Fn(&RuntimeOwner) -> bool,
) -> Result<Outcome, StoreError> {
    let result_sql = outcome_result_sql();
    let mut result_stmt = connection.prepare_cached(&result_sql)?;
    let result_rows = result_stmt.query(params![
        project_id.as_str(),
        chat_id.as_str(),
        welcome_turn,
        MAX_CHAT_TURNS,
    ])?;
    let result = readable_items(result_rows, roots, is_result, 1)?.pop();

    let work_sql = outcome_work_sql();
    let mut work_stmt = connection.prepare_cached(&work_sql)?;
    let mut work_rows = work_stmt.query(params![
        project_id.as_str(),
        chat_id.as_str(),
        welcome_turn,
        MAX_CHAT_TURNS,
    ])?;

    let mut work: Vec<Vec<ItemProjection>> = Vec::new();
    let mut current_key: Option<(String, String, bool)> = None;
    let mut current_items: Vec<ItemProjection> = Vec::new();
    let mut total_decoded = 0_usize;

    while total_decoded < MAX_CHAT_WORK_ITEMS
        && let Some(row) = work_rows.next()?
    {
        let ended: bool = row.get(20)?;
        let item_row = ItemRow::from_row(row)?;
        let session_id = item_row.session_id.clone();
        let turn_id = item_row.turn_id.clone();
        let item = match decode_item(item_row, None, roots) {
            Ok(item) => item,
            Err(error) => {
                tracing::debug!(%error, "skipped an unreadable thread item");
                continue;
            }
        };
        total_decoded += 1;
        let same_turn = current_key
            .as_ref()
            .is_some_and(|(s, t, _)| s == &session_id && t == &turn_id);
        if !same_turn {
            flush_work_group(
                connection,
                &mut current_key,
                &mut current_items,
                &mut work,
                runs,
            )?;
            current_key = Some((session_id, turn_id, ended));
        }
        current_items.push(item);
    }
    flush_work_group(
        connection,
        &mut current_key,
        &mut current_items,
        &mut work,
        runs,
    )?;
    Ok((result, work))
}

fn flush_work_group(
    connection: &Connection,
    current_key: &mut Option<(String, String, bool)>,
    current_items: &mut Vec<ItemProjection>,
    work: &mut Vec<Vec<ItemProjection>>,
    runs: &impl Fn(&RuntimeOwner) -> bool,
) -> Result<(), StoreError> {
    if let Some((_, _, ended)) = current_key.take()
        && !current_items.is_empty()
    {
        let mut items = std::mem::take(current_items);
        if ended {
            settle_ended_turn(connection, &mut items, runs)?;
        }
        work.push(items);
    }
    Ok(())
}

fn outcome_result_sql() -> String {
    format!(
        "WITH newest_turns(session_id, turn_id, s_ord, t_ord) AS (
           SELECT t.session_id, t.id, s.ordinal, t.ordinal
           FROM turns t
           JOIN agent_sessions s ON s.id = t.session_id
           WHERE t.project_id = ?1 AND t.chat_id = ?2 AND t.id <> ?3 AND {visible}
           ORDER BY s.ordinal DESC, t.ordinal DESC, t.id DESC
           LIMIT ?4
         )
         SELECT {cols}
         FROM newest_turns nt
         JOIN items i
           ON i.project_id = ?1 AND i.chat_id = ?2
          AND i.session_id = nt.session_id AND i.turn_id = nt.turn_id
         WHERE i.origin = 'primary' AND i.kind IN ('text', 'error')
         ORDER BY nt.s_ord DESC, nt.t_ord DESC, nt.turn_id DESC, i.ordinal DESC",
        visible = crate::store::turn_undo::visible_turn!("t.session_id", "t.id"),
        cols = item_rows::item_columns_sql("i"),
    )
}

fn outcome_work_sql() -> String {
    format!(
        "WITH newest_turns(session_id, turn_id, ended, s_ord, t_ord) AS (
           SELECT t.session_id, t.id, t.terminal_at IS NOT NULL, s.ordinal, t.ordinal
           FROM turns t
           JOIN agent_sessions s ON s.id = t.session_id
           WHERE t.project_id = ?1 AND t.chat_id = ?2 AND t.id <> ?3 AND {visible}
           ORDER BY s.ordinal DESC, t.ordinal DESC, t.id DESC
           LIMIT ?4
         )
         SELECT {cols}, nt.ended
         FROM newest_turns nt
         JOIN items i
           ON i.project_id = ?1 AND i.chat_id = ?2
          AND i.session_id = nt.session_id AND i.turn_id = nt.turn_id
         WHERE (i.kind IN ('fileChangeDiff', 'collaboration')
           OR (i.kind = 'toolCall'
               AND json_extract(i.payload_json, '$.payload.category')
                   IN ('edit', 'diff', 'create', 'delete', 'move', 'subagent')))
         ORDER BY nt.s_ord DESC, nt.t_ord DESC, nt.turn_id DESC, i.ordinal ASC",
        visible = crate::store::turn_undo::visible_turn!("t.session_id", "t.id"),
        cols = item_rows::item_columns_sql("i"),
    )
}

pub fn load_first_and_latest_prompts(
    database: &Database,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
) -> Result<(Option<String>, Vec<String>), StoreError> {
    let connection = database.read_connection();
    let roots = load_project_roots(&connection, project_id)?;
    let prompts = |turn_id: Option<&str>, direction: &str, limit: usize| {
        let sql = format!(
            "SELECT {} FROM items i JOIN turns t ON t.id=i.turn_id
             JOIN agent_sessions s ON s.id=i.session_id
             WHERE i.project_id=?1 AND i.chat_id=?2 AND i.origin='primary'
               AND i.kind='text' AND (?3 IS NULL OR i.turn_id=?3)
               AND (json_extract(i.payload_json,'$.kind')='userPrompt'
                 OR json_extract(i.payload_json,'$.payload.role')='user') AND {VISIBLE_ITEM}
             ORDER BY s.ordinal {direction},t.ordinal {direction},i.ordinal {direction}",
            item_rows::item_columns_sql("i")
        );
        let mut items = connection.prepare_cached(&sql)?;
        let rows = items.query(params![project_id.as_str(), chat_id.as_str(), turn_id])?;
        readable_items(rows, &roots, |item| prompt_text(item).is_some(), limit)
    };
    let text = |item: &ItemProjection| prompt_text(item).map(str::to_owned);
    let first = prompts(None, "ASC", 1)?.first().and_then(text);
    let Some(newest) = prompts(None, "DESC", 1)?.pop() else {
        return Ok((first, Vec::new()));
    };
    let latest = prompts(Some(newest.turn_id.as_str()), "ASC", MAX_CHAT_WORK_ITEMS)?;
    Ok((first, latest.iter().filter_map(text).collect()))
}

pub(in crate::store) fn turn_items_sql(filter: &str) -> String {
    format!(
        "SELECT {} FROM items
         WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4 AND {filter}",
        item_rows::item_columns_sql("items")
    )
}

pub(in crate::store) fn readable_items(
    mut rows: rusqlite::Rows<'_>,
    roots: &[SageRootId],
    wanted: fn(&ItemProjection) -> bool,
    limit: usize,
) -> Result<Vec<ItemProjection>, StoreError> {
    let mut items = Vec::new();
    while items.len() < limit
        && let Some(row) = rows.next()?
    {
        match decode_item(ItemRow::from_row(row)?, None, roots) {
            Ok(item) if wanted(&item) => items.push(item),
            Ok(_) => {}
            Err(error) => tracing::debug!(%error, "skipped an unreadable thread item"),
        }
    }
    Ok(items)
}

pub(in crate::store) fn prompt_text(item: &ItemProjection) -> Option<&str> {
    let (ItemContent::UserPrompt { text }
    | ItemContent::Text {
        role: TextRole::User,
        text,
        ..
    }) = &item.content
    else {
        return None;
    };
    Some(text.as_str().trim()).filter(|text| !text.is_empty())
}

fn is_result(item: &ItemProjection) -> bool {
    match &item.content {
        ItemContent::Text {
            role: TextRole::Assistant,
            text,
            ..
        } => !text.as_str().trim().is_empty(),
        ItemContent::Error { kind: None, .. } => true,
        _ => false,
    }
}
