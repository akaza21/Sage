use rusqlite::{Connection, params};
use sage_acp_protocol::{
    contract::{SageChatId, SageProjectId, SageRootId},
    scheduler::RuntimeOwner,
};
use sage_db::database::Database;
use serde_json::json;

use super::{
    StoreError,
    child_transcript::{project_settled_children, settled::settle_lost_item},
    history::load_project_roots,
    item_rows, legacy_welcome,
    projection_decode::decode_item,
    queries,
};
use crate::projection::{ItemContent, ItemProjection, TextRole};

const MAX_THREAD_CHATS: i64 = 128;
const MAX_CHAT_TURNS: i64 = 500;
const MAX_CHAT_WORK_ITEMS: usize = 2_000;

const LISTED_THREADS: &str = "WITH RECURSIVE open_chats(id,project_id,pinned) AS MATERIALIZED (
       SELECT t.chat_id,t.project_id,w.pinned FROM chat_tabs t
       JOIN projects p ON p.id=t.project_id AND p.kind IN ('user','privateChat')
       JOIN workbench_tabs w ON w.id=t.tab_id
       WHERE COALESCE(json_extract(w.metadata_json,'$.ephemeral'),0)=0
         AND NOT EXISTS(SELECT 1 FROM delegated_subthreads d WHERE d.child_chat_id=t.chat_id)
     ), family(chat_id,ancestor_id) AS (
       SELECT id,id FROM open_chats
     UNION
       SELECT f.chat_id,l.parent_chat_id FROM family f
       JOIN chat_lineage l ON l.child_chat_id=f.ancestor_id
         AND l.parent_project_id=l.child_project_id
     UNION
       SELECT f.chat_id,d.parent_chat_id FROM family f
       JOIN delegated_subthreads d ON d.child_chat_id=f.ancestor_id
     UNION
       SELECT f.chat_id,m.id FROM family f JOIN workbench_tabs w ON w.id=f.ancestor_id
       JOIN chats m ON m.id=json_extract(w.metadata_json,'$.parentChatId')
         AND m.project_id=w.project_id
     )
     SELECT c.project_id,IIF(p.kind='user',p.name,NULL),c.id,c.title,c.updated_at,o.pinned,
       (SELECT s.binding_id FROM agent_sessions s
        WHERE s.project_id=c.project_id AND s.chat_id=c.id
        ORDER BY s.ordinal DESC,s.id DESC LIMIT 1),c.created_at
     FROM open_chats o JOIN chats c ON c.id=o.id JOIN projects p ON p.id=c.project_id
     WHERE (?1 IS NULL OR c.id IN (SELECT value FROM json_each(?1)))
       AND c.id NOT IN (SELECT f.chat_id FROM family f JOIN open_chats a ON a.id=f.ancestor_id
                        WHERE f.ancestor_id<>f.chat_id)
     ORDER BY c.updated_at DESC,c.id";

const THREAD_CHATS: &str = "WITH RECURSIVE side_chats(chat_id,parent_chat_id) AS MATERIALIZED (
       SELECT id,json_extract(metadata_json,'$.parentChatId') FROM workbench_tabs
       WHERE project_id=?1 AND kind='chat' AND json_extract(metadata_json,'$.parentChatId') IS NOT NULL
     ), thread(thread_id,chat_id,parent_chat_id,subagent,attached) AS (
       SELECT id,id,NULL,0,1 FROM chats
       WHERE project_id=?1 AND id IN (SELECT value FROM json_each(?2))
     UNION
       SELECT t.thread_id,l.child_chat_id,l.parent_chat_id,t.subagent,
         EXISTS(SELECT 1 FROM chat_tabs c WHERE c.project_id=?1 AND c.chat_id=l.child_chat_id)
       FROM thread t
       CROSS JOIN chat_lineage l ON l.parent_project_id=?1 AND l.parent_chat_id=t.chat_id
     UNION
       SELECT t.thread_id,s.chat_id,t.chat_id,t.subagent,t.attached FROM thread t
       JOIN side_chats s ON s.parent_chat_id=t.chat_id
     UNION
       SELECT t.thread_id,d.child_chat_id,d.parent_chat_id,1,t.attached FROM thread t
       CROSS JOIN delegated_subthreads d ON d.project_id=?1 AND d.parent_chat_id=t.chat_id
     ), ranked AS (
       SELECT t.*,c.created_at,d.lifecycle,d.wait_reason,ROW_NUMBER() OVER (
         PARTITION BY t.thread_id
         ORDER BY t.chat_id=t.thread_id DESC,
           COALESCE(d.lifecycle IN ('queued','starting','running','waiting'),0) DESC,
           c.updated_at DESC,c.id
       ) AS place
       FROM thread t JOIN chats c ON c.id=t.chat_id
       LEFT JOIN delegated_subthreads d ON d.child_chat_id=t.chat_id WHERE t.attached
     )
     SELECT thread_id,chat_id,parent_chat_id,subagent,created_at,lifecycle,wait_reason
     FROM ranked WHERE place<=?3 ORDER BY thread_id,place";

const NEWEST_TURNS: &str = concat!(
    "SELECT t.session_id,t.id,t.terminal_at IS NOT NULL FROM turns t JOIN agent_sessions s ON s.id=t.session_id
     WHERE t.project_id=?1 AND t.chat_id=?2 AND t.id<>?3 AND ",
    super::turn_undo::visible_turn!("t.session_id", "t.id"),
    " ORDER BY s.ordinal DESC,t.ordinal DESC,t.id DESC LIMIT ?4"
);

const VISIBLE_ITEM: &str = super::turn_undo::visible_turn!("i.session_id", "i.turn_id");

const RESULT_ITEMS: &str = "origin='primary' AND kind IN ('text','error') ORDER BY ordinal DESC";

const WORK_ITEMS: &str = "(kind IN ('fileChangeDiff','collaboration') OR (kind='toolCall'
       AND json_extract(payload_json,'$.payload.category')
         IN ('edit','diff','create','delete','move','subagent')))
     ORDER BY ordinal";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedThread {
    pub project_id: String,
    pub project_name: Option<String>,
    pub thread_id: String,
    pub title: String,
    pub updated_at: i64,
    pub pinned: bool,
    pub binding_id: Option<String>,
    pub created_at: i64,
}

#[derive(Debug)]
pub struct ThreadMember {
    pub thread_id: String,
    pub parent_chat_id: Option<String>,
    pub subagent: bool,
    pub created_at: i64,
    pub lifecycle: Option<String>,
    pub wait_reason: Option<String>,
    pub status: queries::ChatStatus,
}

#[derive(Debug)]
pub struct ThreadChat {
    pub member: ThreadMember,
    pub result: Option<ItemProjection>,
    pub work: Vec<Vec<ItemProjection>>,
}

pub fn list_threads(
    database: &Database,
    only: Option<&[String]>,
) -> Result<Vec<ListedThread>, StoreError> {
    let threads = database
        .read_connection()
        .prepare_cached(LISTED_THREADS)?
        .query_map([only.map(|ids| json!(ids).to_string())], |row| {
            Ok(ListedThread {
                project_id: row.get(0)?,
                project_name: row.get(1)?,
                thread_id: row.get(2)?,
                title: row.get(3)?,
                updated_at: row.get(4)?,
                pinned: row.get(5)?,
                binding_id: row.get(6)?,
                created_at: row.get(7)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(threads)
}

pub fn load_thread_members(
    database: &Database,
    project_id: &SageProjectId,
    thread_ids: &[&str],
) -> Result<Vec<ThreadMember>, StoreError> {
    let connection = database.read_connection();
    thread_members(&connection, project_id, thread_ids)?
        .map(|member| Ok(member?.0))
        .collect()
}

pub fn turn_started_since(
    database: &Database,
    chat_id: &str,
    since: i64,
) -> Result<bool, StoreError> {
    let started = database.read_connection().query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE chat_id=?1 AND created_at>=?2)",
        params![chat_id, since],
        |row| row.get(0),
    )?;
    Ok(started)
}

pub fn load_thread(
    database: &Database,
    project_id: &SageProjectId,
    thread_chat_id: &SageChatId,
    runs: impl Fn(&RuntimeOwner) -> bool,
) -> Result<Vec<ThreadChat>, StoreError> {
    let connection = database.read_connection();
    let roots = load_project_roots(&connection, project_id)?;
    thread_members(&connection, project_id, &[thread_chat_id.as_str()])?
        .map(|member| {
            let (member, welcome) = member?;
            let (result, work) = load_outcome(
                &connection,
                project_id,
                &member.status.chat_id,
                welcome.as_deref().unwrap_or_default(),
                &roots,
                &runs,
            )?;
            Ok(ThreadChat {
                member,
                result,
                work,
            })
        })
        .collect()
}

type MemberAndWelcome = (ThreadMember, Option<String>);

fn thread_members<'a>(
    connection: &'a Connection,
    project_id: &'a SageProjectId,
    thread_ids: &[&str],
) -> Result<impl Iterator<Item = Result<MemberAndWelcome, StoreError>> + 'a, StoreError> {
    let members = connection
        .prepare_cached(THREAD_CHATS)?
        .query_map(
            params![
                project_id.as_str(),
                json!(thread_ids).to_string(),
                MAX_THREAD_CHATS
            ],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )?
        .collect::<Result<Vec<MemberRow>, _>>()?;
    Ok(members.into_iter().map(
        move |(
            thread_id,
            chat_id,
            parent_chat_id,
            subagent,
            created_at,
            lifecycle,
            wait_reason,
        )| {
            let chat_id =
                SageChatId::parse(chat_id).map_err(|_| StoreError::Corrupt("thread chat id"))?;
            let welcome = legacy_welcome::turn_id(connection, chat_id.as_str())?;
            let status = queries::load_chat_status(
                connection,
                project_id.clone(),
                chat_id,
                welcome.as_deref(),
            )?;
            let member = ThreadMember {
                thread_id,
                parent_chat_id,
                subagent,
                created_at,
                lifecycle,
                wait_reason,
                status,
            };
            Ok((member, welcome))
        },
    ))
}

type MemberRow = (
    String,
    String,
    Option<String>,
    bool,
    i64,
    Option<String>,
    Option<String>,
);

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
            item_rows::item_columns_sql(Some("i"))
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

type Outcome = (Option<ItemProjection>, Vec<Vec<ItemProjection>>);

fn load_outcome(
    connection: &Connection,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    welcome_turn: &str,
    roots: &[SageRootId],
    runs: &impl Fn(&RuntimeOwner) -> bool,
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
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?
        .collect::<Result<Vec<(String, String, bool)>, _>>()?;
    let mut results = connection.prepare_cached(&turn_items_sql(RESULT_ITEMS))?;
    let mut work_items = connection.prepare_cached(&turn_items_sql(WORK_ITEMS))?;
    let (mut result, mut work, mut remaining) = (None, Vec::new(), MAX_CHAT_WORK_ITEMS);
    for (session_id, turn_id, ended) in turns {
        let scope = [project_id.as_str(), chat_id.as_str(), &session_id, &turn_id];
        if result.is_none() {
            result = readable_items(results.query(scope)?, roots, is_result, 1)?.pop();
        }
        let mut items = readable_items(work_items.query(scope)?, roots, |_| true, remaining)?;
        if ended {
            for item in &mut items {
                project_settled_children(connection, item)?;
                settle_lost_item(item, runs)?;
            }
        }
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

fn prompt_text(item: &ItemProjection) -> Option<&str> {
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
