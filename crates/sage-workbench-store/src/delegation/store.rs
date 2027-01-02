use rusqlite::{Transaction, params};
use sage_acp_core::{ChatTitleSource, canonical_chat_title};
use sage_core::{error::AppError, limits::LIMITS, time::now_millis};
use sage_db::{database::Database, query::Query};
use uuid::Uuid;

use super::{
    DelegatedSubthreadSummary, DelegationStoreError, DelegationToolKind,
    MAX_ACTIVE_CHILDREN_PER_PARENT, MAX_ACTIVE_DELEGATED_GLOBAL, MAX_DELEGATION_DEPTH,
    MAX_SUBTHREADS_PER_PARENT, WaitReason, WakeMode, WorkspaceMode, requests::DelegationRequest,
    store_queries::delegated_subthread_in,
};
use crate::{chat::lifecycle::create::count_new_chat, named::Named};

pub struct CreateSubthreadInput<'a> {
    pub project_id: &'a str,
    pub parent_chat_id: &'a str,
    pub parent_turn_id: Option<&'a str>,
    pub title: &'a str,
    pub role: &'a str,
    pub binding_id: Option<&'a str>,
    pub model_id: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub access_mode: &'a str,
    pub workspace_mode: WorkspaceMode,
    pub wake_mode: WakeMode,
    pub wait_reason: Option<WaitReason>,
    pub initial_prompt: &'a str,
    pub client_request: Option<(&'a str, [u8; 32])>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateSubthreadOutcome {
    Created(Box<DelegatedSubthreadSummary>),
    Replayed(String),
}

pub fn chat_delegation_depth(database: &Database, project_id: &str, chat_id: &str) -> i64 {
    let depth = database.connection().maybe(
        "SELECT depth FROM delegated_subthreads WHERE project_id=?1 AND child_chat_id=?2",
        params![project_id, chat_id],
        |row| row.get(0),
    );
    depth.ok().flatten().unwrap_or(0)
}

pub fn create_delegated_subthread(
    database: &Database,
    input: CreateSubthreadInput<'_>,
    build_request_result: impl FnOnce(&DelegatedSubthreadSummary) -> String,
) -> Result<CreateSubthreadOutcome, DelegationStoreError> {
    if input.workspace_mode == WorkspaceMode::Worktree {
        return Err(DelegationStoreError::WorktreeUnavailable);
    }
    let invalid = |reason: &str| Err(DelegationStoreError::InvalidInput(reason.into()));
    let title = canonical_chat_title(input.title)
        .map_err(|error| DelegationStoreError::InvalidInput(error.to_string()))?;
    let role = input.role.trim();
    if role.len() > 128 || role.chars().any(char::is_control) {
        return invalid("Sub-thread role must be at most 128 bytes without control characters");
    }
    if input.effort.is_some_and(|effort| {
        effort.is_empty() || effort.len() > 32 || effort.chars().any(char::is_control)
    }) {
        return invalid("Sub-thread effort must be 1..32 non-control bytes");
    }
    if input.initial_prompt.is_empty() || input.initial_prompt.len() > 16_384 {
        return invalid("Sub-thread initial prompt must be 1..16384 bytes");
    }

    database.change(|tx| {
        let request = input
            .client_request
            .map(|(client_request_id, args_sha256)| DelegationRequest {
                project_id: input.project_id,
                parent_chat_id: input.parent_chat_id,
                tool: DelegationToolKind::Spawn,
                client_request_id,
                args_sha256,
            });
        if let Some(request) = request
            && let Some(result) = request.recorded_result_in(tx)?
        {
            return Ok(CreateSubthreadOutcome::Replayed(result));
        }
        let (root_chat_id, depth) = admit_child(tx, &input)?;
        let now = now_millis();
        let child_chat_id = format!("sub-{}", Uuid::new_v4());
        tx.run(
            "INSERT INTO chats(
           id,project_id,ordinal,title,projection_revision,created_at,updated_at,title_source
         ) SELECT ?1,?2,COALESCE(MAX(ordinal),-1)+1,?3,0,?4,?4,?5 FROM chats WHERE project_id=?2",
            params![
                child_chat_id,
                input.project_id,
                title,
                now,
                ChatTitleSource::User.as_str(),
            ],
        )?;
        count_new_chat(tx, input.project_id).map_err(|error| match error {
            AppError::ResourceLimit(message) => {
                let project_count: i64 = tx
                    .query_row(
                        "SELECT chat_count FROM acp_project_usage WHERE project_id=?1",
                        [input.project_id],
                        |row| row.get(0),
                    )
                    .unwrap_or(0);
                let (resource, limit) = if project_count >= LIMITS.durable.chats_per_project as i64
                {
                    ("projectChats", LIMITS.durable.chats_per_project as i64)
                } else {
                    ("globalChats", LIMITS.durable.chats_global as i64)
                };
                DelegationStoreError::StorageCapacity {
                    resource,
                    limit,
                    message,
                }
            }
            error => error.into(),
        })?;
        tx.run(
            "INSERT INTO delegated_subthreads(
           child_chat_id,project_id,parent_chat_id,root_chat_id,parent_turn_id,
           depth,role,requested_binding_id,requested_model_id,requested_effort,
           access_mode,workspace_mode,lifecycle,wait_reason,wake_mode,
           settle_generation,notified_generation,acked_generation,initial_prompt,
           last_progress_at,created_at,updated_at
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'queued',?13,?14,0,0,0,?15,?16,?16,?16)",
            params![
                child_chat_id,
                input.project_id,
                input.parent_chat_id,
                root_chat_id,
                input.parent_turn_id,
                depth,
                role,
                input.binding_id,
                input.model_id,
                input.effort,
                input.access_mode,
                input.workspace_mode.as_str(),
                Named(input.wait_reason),
                input.wake_mode.as_str(),
                input.initial_prompt,
                now,
            ],
        )?;
        let created = delegated_subthread_in(tx, input.project_id, &child_chat_id)?
            .ok_or(DelegationStoreError::NotFound)?;
        if let Some(request) = request {
            request.record_in(tx, &build_request_result(&created))?;
        }
        Ok(CreateSubthreadOutcome::Created(Box::new(created)))
    })
}

fn admit_child(
    tx: &Transaction<'_>,
    input: &CreateSubthreadInput<'_>,
) -> Result<(String, i64), DelegationStoreError> {
    let parent: Option<(String, i64)> = tx.maybe(
        "SELECT COALESCE(d.root_chat_id, c.id), COALESCE(d.depth, 0) + 1
         FROM chats c LEFT JOIN delegated_subthreads d
           ON d.project_id = c.project_id AND d.child_chat_id = c.id
         WHERE c.project_id=?1 AND c.id=?2",
        params![input.project_id, input.parent_chat_id],
        |row| row.try_into(),
    )?;
    let (root_chat_id, depth) = parent.ok_or(DelegationStoreError::ParentNotFound)?;
    if depth > MAX_DELEGATION_DEPTH {
        return Err(DelegationStoreError::CapDepth {
            limit: MAX_DELEGATION_DEPTH,
        });
    }
    let total: i64 = tx.value(
        "SELECT COUNT(*) FROM delegated_subthreads WHERE project_id=?1 AND parent_chat_id=?2",
        params![input.project_id, input.parent_chat_id],
    )?;
    if total >= MAX_SUBTHREADS_PER_PARENT {
        return Err(DelegationStoreError::CapLifetime {
            limit: MAX_SUBTHREADS_PER_PARENT,
            total,
        });
    }
    let (for_parent, everywhere, writers): (i64, i64, i64) = tx.one(
        "SELECT COUNT(*) FILTER (WHERE project_id=?1 AND parent_chat_id=?2), COUNT(*),
                COUNT(*) FILTER (WHERE project_id=?1 AND workspace_mode='shared')
         FROM delegated_subthreads WHERE lifecycle IN ('queued','starting','running','waiting')",
        params![input.project_id, input.parent_chat_id],
        |row| row.try_into(),
    )?;
    if for_parent >= MAX_ACTIVE_CHILDREN_PER_PARENT {
        return Err(DelegationStoreError::CapActiveParent {
            limit: MAX_ACTIVE_CHILDREN_PER_PARENT,
            active: for_parent,
        });
    }
    if everywhere >= MAX_ACTIVE_DELEGATED_GLOBAL {
        return Err(DelegationStoreError::CapActiveGlobal {
            limit: MAX_ACTIVE_DELEGATED_GLOBAL,
            active: everywhere,
        });
    }
    if input.workspace_mode == WorkspaceMode::Shared && writers > 0 {
        return Err(DelegationStoreError::WriterBusy);
    }
    Ok((root_chat_id, depth))
}
