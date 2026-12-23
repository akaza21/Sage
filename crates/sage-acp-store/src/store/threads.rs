use rusqlite::{Connection, params};
use sage_acp_protocol::contract::{SageChatId, SageProjectId, SageRootId};
use sage_db::database::Database;

use super::{
    StoreError, history::load_project_roots, item_rows, legacy_welcome,
    projection_decode::decode_item, queries,
};
use crate::projection::{ItemContent, ItemProjection, TextRole};

const MAX_THREAD_CHATS: i64 = 128;
const MAX_CHAT_TURNS: i64 = 500;
const MAX_CHAT_WORK_ITEMS: usize = 2_000;

const THREAD_CHATS: &str = "WITH RECURSIVE side_chats(chat_id,parent_chat_id) AS MATERIALIZED (
       SELECT id,json_extract(metadata_json,'$.parentChatId') FROM workbench_tabs
       WHERE project_id=?1 AND kind='chat' AND json_extract(metadata_json,'$.ephemeral')=1
     ), thread(chat_id,parent_chat_id,subagent,attached) AS (
       SELECT id,NULL,0,1 FROM chats WHERE project_id=?1 AND id=?2
     UNION
       SELECT l.child_chat_id,l.parent_chat_id,t.subagent,
         EXISTS(SELECT 1 FROM chat_tabs c WHERE c.project_id=?1 AND c.chat_id=l.child_chat_id)
       FROM thread t
       CROSS JOIN chat_lineage l ON l.parent_project_id=?1 AND l.parent_chat_id=t.chat_id
     UNION
       SELECT s.chat_id,t.chat_id,t.subagent,t.attached FROM thread t
       JOIN side_chats s ON s.parent_chat_id=t.chat_id
     UNION
       SELECT d.child_chat_id,d.parent_chat_id,1,t.attached FROM thread t
       CROSS JOIN delegated_subthreads d ON d.project_id=?1 AND d.parent_chat_id=t.chat_id
     )
     SELECT t.chat_id,t.parent_chat_id,t.subagent
     FROM thread t JOIN chats c ON c.id=t.chat_id WHERE t.attached
     ORDER BY t.chat_id=?2 DESC,c.updated_at DESC LIMIT ?3";

const NEWEST_TURNS: &str = concat!(
    "SELECT t.session_id,t.id FROM turns t JOIN agent_sessions s ON s.id=t.session_id
     WHERE t.project_id=?1 AND t.chat_id=?2 AND t.id<>?3 AND ",
    super::turn_undo::visible_turn!("t.session_id", "t.id"),
    " ORDER BY s.ordinal DESC,t.ordinal DESC,t.id DESC LIMIT ?4"
);

const RESULT_ITEMS: &str = "origin='primary' AND kind IN ('text','error') ORDER BY ordinal DESC";

const WORK_ITEMS: &str = "(kind IN ('fileChangeDiff','collaboration') OR (kind='toolCall'
       AND json_extract(payload_json,'$.payload.category')
         IN ('edit','diff','create','delete','move','subagent')))
     ORDER BY ordinal";

#[derive(Debug)]
pub struct ThreadChat {
    pub parent_chat_id: Option<String>,
    pub subagent: bool,
    pub status: queries::ChatStatus,
    pub result: Option<ItemProjection>,
    pub work: Vec<Vec<ItemProjection>>,
}

pub fn load_thread(
    database: &Database,
    project_id: &SageProjectId,
    thread_chat_id: &SageChatId,
) -> Result<Vec<ThreadChat>, StoreError> {
    let connection = database.read_connection();
    let roots = load_project_roots(&connection, project_id)?;
    let members = connection
        .prepare_cached(THREAD_CHATS)?
        .query_map(
            params![
                project_id.as_str(),
                thread_chat_id.as_str(),
                MAX_THREAD_CHATS
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?
        .collect::<Result<Vec<(String, Option<String>, bool)>, _>>()?;
    members
        .into_iter()
        .map(|(chat_id, parent_chat_id, subagent)| {
            let chat_id =
                SageChatId::parse(chat_id).map_err(|_| StoreError::Corrupt("thread chat id"))?;
            let welcome = legacy_welcome::turn_id(&connection, chat_id.as_str())?;
            let (result, work) = load_outcome(
                &connection,
                project_id,
                &chat_id,
                welcome.as_deref().unwrap_or_default(),
                &roots,
            )?;
            Ok(ThreadChat {
                parent_chat_id,
                subagent,
                status: queries::load_chat_status(
                    &connection,
                    project_id.clone(),
                    chat_id,
                    welcome.as_deref(),
                )?,
                result,
                work,
            })
        })
        .collect()
}

type Outcome = (Option<ItemProjection>, Vec<Vec<ItemProjection>>);

fn load_outcome(
    connection: &Connection,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    welcome_turn: &str,
    roots: &[SageRootId],
) -> Result<Outcome, StoreError> {
    let turns = connection
        .prepare_cached(NEWEST_TURNS)?
        .query_map(
            params![
                project_id.as_str(),
                chat_id.as_str(),
                welcome_turn,
                MAX_CHAT_TURNS
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
        .collect::<Result<Vec<(String, String)>, _>>()?;
    let mut results = connection.prepare_cached(&turn_items_sql(RESULT_ITEMS))?;
    let mut work_items = connection.prepare_cached(&turn_items_sql(WORK_ITEMS))?;
    let (mut result, mut work, mut remaining) = (None, Vec::new(), MAX_CHAT_WORK_ITEMS);
    for (session_id, turn_id) in turns {
        let scope = [project_id.as_str(), chat_id.as_str(), &session_id, &turn_id];
        if result.is_none() {
            result = readable_items(results.query(scope)?, roots, is_result, 1)?.pop();
        }
        let items = readable_items(work_items.query(scope)?, roots, |_| true, remaining)?;
        remaining -= items.len();
        if !items.is_empty() {
            work.push(items);
        }
        if remaining == 0 && result.is_some() {
            break;
        }
    }
    Ok((result, work))
}

fn turn_items_sql(filter: &str) -> String {
    format!(
        "SELECT {} FROM items
         WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4 AND {filter}",
        item_rows::item_columns_sql(None)
    )
}

fn readable_items(
    mut rows: rusqlite::Rows<'_>,
    roots: &[SageRootId],
    wanted: fn(&ItemProjection) -> bool,
    limit: usize,
) -> Result<Vec<ItemProjection>, StoreError> {
    let mut items = Vec::new();
    while items.len() < limit
        && let Some(row) = rows.next()?
    {
        match decode_item(item_rows::item_row_from_sql(row)?, None, roots) {
            Ok(item) if wanted(&item) => items.push(item),
            Ok(_) => {}
            Err(error) => tracing::debug!(%error, "skipped an unreadable thread item"),
        }
    }
    Ok(items)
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
