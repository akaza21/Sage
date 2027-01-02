use std::collections::HashSet;

use rusqlite::{Connection, params};
use sage_acp_protocol::{
    contract::{SageChatId, SageProjectId},
    scheduler::RuntimeOwner,
};
use sage_db::database::Database;
use serde_json::json;

use super::{
    StoreError,
    history::load_project_roots,
    queries,
    rows::{Rows, row},
    status_batch,
};
use crate::projection::ItemProjection;

mod list_sql;
mod outcome;

pub(super) use outcome::{WORK_ITEMS, prompt_text, readable_items, turn_items_sql};
pub use outcome::{load_first_and_latest_prompts, load_thread_outcome};

const MAX_THREAD_CHATS: i64 = 128;
pub const MAX_THREAD_MEMBERS_BATCH_ROOTS: usize = 128;

row! {
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ListedThread {
        pub project_id: String,
        pub project_name: Option<String>,
        pub thread_id: String,
        pub title: String,
        pub updated_at: i64,
        pub pinned: bool,
        pub binding_id: Option<String>,
        pub created_at: i64,
        pub parent_chat_id: Option<String>,
    }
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
pub struct ThreadMembersBatch {
    pub members: Vec<ThreadMember>,
    pub missing_thread_ids: Vec<String>,
}

#[derive(Debug)]
pub struct ThreadChat {
    pub member: ThreadMember,
    pub result: Option<ItemProjection>,
    pub work: Vec<Vec<ItemProjection>>,
}

/// Lists active thread roots. When `only` is `Some(ids)`, runs the selective
/// PK-only `NOT MATERIALIZED` query (#1393) instead of scanning all open chats.
pub fn list_threads(
    database: &Database,
    only: Option<&[String]>,
) -> Result<Vec<ListedThread>, StoreError> {
    if matches!(only, Some([])) {
        return Ok(Vec::new());
    }
    let connection = database.read_connection();
    list_threads_in(&connection, only)
}

pub fn list_threads_in(
    connection: &Connection,
    only: Option<&[String]>,
) -> Result<Vec<ListedThread>, StoreError> {
    match only {
        None => Ok(connection.cached_rows(list_sql::LISTED_THREADS, [])?),
        Some([]) => Ok(Vec::new()),
        Some(ids) => Ok(
            connection.cached_rows(list_sql::LISTED_THREADS_BY_IDS, [json!(ids).to_string()])?
        ),
    }
}

pub fn load_thread_members(
    database: &Database,
    project_id: &SageProjectId,
    thread_ids: &[&str],
) -> Result<Vec<ThreadMember>, StoreError> {
    if thread_ids.is_empty() {
        return Ok(Vec::new());
    }
    let connection = database.read_connection();
    Ok(thread_members(&connection, project_id, thread_ids)?
        .into_iter()
        .map(|(member, _)| member)
        .collect())
}

/// Cross-project batched member loader for `#1396` enforcing at most 128 unique
/// `(project_id, thread_id)` roots across all projects in one read snapshot and
/// constant (`<= 6`) SQL statements.
pub fn load_thread_members_batch(
    database: &Database,
    project_threads: &[(&str, &str)],
) -> Result<ThreadMembersBatch, StoreError> {
    if project_threads.is_empty() {
        return Ok(ThreadMembersBatch {
            members: Vec::new(),
            missing_thread_ids: Vec::new(),
        });
    }
    let mut seen = HashSet::with_capacity(project_threads.len());
    let mut unique: Vec<(&str, &str)> = Vec::with_capacity(project_threads.len());
    for &(project_id, thread_id) in project_threads {
        if seen.insert((project_id, thread_id)) {
            unique.push((project_id, thread_id));
        }
    }
    if unique.len() > MAX_THREAD_MEMBERS_BATCH_ROOTS {
        return Err(StoreError::Capacity {
            resource: "threadMembersBatch",
            limit: MAX_THREAD_MEMBERS_BATCH_ROOTS as u64,
        });
    }

    let connection = database.read_connection();
    let req_json =
        serde_json::to_string(&unique).map_err(|_| StoreError::Corrupt("thread batch request"))?;
    let rows: Vec<BatchMemberRow> = connection.cached_rows(
        list_sql::THREAD_CHATS_BATCH,
        params![req_json, MAX_THREAD_CHATS],
    )?;

    let found_roots: HashSet<(&str, &str)> = rows
        .iter()
        .map(|row| (row.0.as_str(), row.1.as_str()))
        .collect();
    let missing_thread_ids = unique
        .iter()
        .filter(|pair| !found_roots.contains(pair))
        .map(|(_, thread_id)| (*thread_id).to_owned())
        .collect();

    if rows.is_empty() {
        return Ok(ThreadMembersBatch {
            members: Vec::new(),
            missing_thread_ids,
        });
    }

    let status_keys: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| (row.0.as_str(), row.2.as_str()))
        .collect();
    let (mut statuses, _) = status_batch::load_chat_statuses_in(&connection, &status_keys)?;
    let mut members = Vec::with_capacity(rows.len());
    for (
        project_id,
        thread_id,
        chat_id,
        parent_chat_id,
        subagent,
        created_at,
        lifecycle,
        wait_reason,
    ) in rows
    {
        let status = statuses
            .remove(&(project_id, chat_id))
            .ok_or(StoreError::Conflict("chat"))?;
        members.push(ThreadMember {
            thread_id,
            parent_chat_id,
            subagent,
            created_at,
            lifecycle,
            wait_reason,
            status,
        });
    }
    Ok(ThreadMembersBatch {
        members,
        missing_thread_ids,
    })
}

pub fn turn_started_since(
    database: &Database,
    chat_id: &str,
    since: i64,
) -> Result<bool, StoreError> {
    let started = database.read_connection().one(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE chat_id=?1 AND created_at>=?2)",
        params![chat_id, since],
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
    let members = thread_members(&connection, project_id, &[thread_chat_id.as_str()])?;
    let mut out = Vec::with_capacity(members.len());
    for (member, welcome) in members {
        let (result, work) = outcome::load_outcome(
            &connection,
            project_id,
            &member.status.chat_id,
            welcome.as_deref().unwrap_or_default(),
            &roots,
            &runs,
        )?;
        out.push(ThreadChat {
            member,
            result,
            work,
        });
    }
    Ok(out)
}

type MemberAndWelcome = (ThreadMember, Option<String>);

fn thread_members(
    connection: &Connection,
    project_id: &SageProjectId,
    thread_ids: &[&str],
) -> Result<Vec<MemberAndWelcome>, StoreError> {
    if thread_ids.is_empty() {
        return Ok(Vec::new());
    }
    let members: Vec<MemberRow> = connection.cached_rows(
        list_sql::THREAD_CHATS,
        params![
            project_id.as_str(),
            json!(thread_ids).to_string(),
            MAX_THREAD_CHATS
        ],
    )?;
    if members.is_empty() {
        return Ok(Vec::new());
    }
    let pairs: Vec<(&str, &str)> = members
        .iter()
        .map(|row| (project_id.as_str(), row.1.as_str()))
        .collect();
    let (mut statuses, welcomes) = status_batch::load_chat_statuses_in(connection, &pairs)?;
    let mut out = Vec::with_capacity(members.len());
    for (thread_id, chat_id, parent_chat_id, subagent, created_at, lifecycle, wait_reason) in
        members
    {
        let welcome = welcomes.get(&chat_id).cloned();
        let status = statuses
            .remove(&(project_id.as_str().to_owned(), chat_id))
            .ok_or(StoreError::Conflict("chat"))?;
        out.push((
            ThreadMember {
                thread_id,
                parent_chat_id,
                subagent,
                created_at,
                lifecycle,
                wait_reason,
                status,
            },
            welcome,
        ));
    }
    Ok(out)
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

type BatchMemberRow = (
    String,
    String,
    String,
    Option<String>,
    bool,
    i64,
    Option<String>,
    Option<String>,
);
