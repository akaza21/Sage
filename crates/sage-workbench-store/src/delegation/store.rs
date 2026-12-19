use rusqlite::{OptionalExtension, params};
use sage_acp_core::{ChatTitleSource, canonical_chat_title};
use sage_core::{limits::LIMITS, time::now_millis};
use sage_db::{database::Database, error::SqliteResultExt};
use uuid::Uuid;

use super::{
    DelegationStoreError, DelegationToolKind, MAX_ACTIVE_CHILDREN_PER_PARENT,
    MAX_ACTIVE_DELEGATED_GLOBAL, MAX_DELEGATION_DEPTH, MAX_REQUESTS_PER_PARENT,
    MAX_SUBTHREADS_PER_PARENT, REQUEST_RETENTION_MS, WaitReason, WakeMode, WorkspaceMode,
};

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
pub struct CreatedSubthread {
    pub child_chat_id: String,
    pub root_chat_id: String,
    pub depth: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateSubthreadOutcome {
    Created(CreatedSubthread),
    Replayed(String),
}

pub fn chat_delegation_depth(database: &Database, project_id: &str, chat_id: &str) -> i64 {
    database
        .connection()
        .query_row(
            "SELECT depth FROM delegated_subthreads WHERE project_id=?1 AND child_chat_id=?2",
            params![project_id, chat_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or(0)
}

pub fn create_delegated_subthread(
    database: &Database,
    input: CreateSubthreadInput<'_>,
    build_request_result: impl FnOnce(&CreatedSubthread) -> String,
) -> Result<CreateSubthreadOutcome, DelegationStoreError> {
    if input.workspace_mode == WorkspaceMode::Worktree {
        return Err(DelegationStoreError::WorktreeUnavailable);
    }
    let title = canonical_chat_title(input.title)
        .map_err(|err| DelegationStoreError::InvalidInput(err.to_string()))?;
    let role = input.role.trim();
    if role.len() > 128 || role.chars().any(char::is_control) {
        return Err(DelegationStoreError::InvalidInput(
            "Sub-thread role must be at most 128 bytes without control characters".into(),
        ));
    }
    if let Some(effort) = input.effort
        && (effort.is_empty() || effort.len() > 32 || effort.chars().any(char::is_control))
    {
        return Err(DelegationStoreError::InvalidInput(
            "Sub-thread effort must be 1..32 non-control bytes".into(),
        ));
    }

    if input.initial_prompt.is_empty() || input.initial_prompt.len() > 16_384 {
        return Err(DelegationStoreError::InvalidInput(
            "Sub-thread initial prompt must be 1..16384 bytes".into(),
        ));
    }

    let now = now_millis();
    let mut connection = database.write_connection()?;
    let transaction = connection.transaction().db()?;

    if let Some((request_id, digest)) = input.client_request {
        let existing: Option<(Vec<u8>, String)> = transaction
            .query_row(
                "SELECT args_sha256, result_json FROM delegation_requests
                 WHERE project_id=?1 AND parent_chat_id=?2 AND tool=?3 AND client_request_id=?4",
                params![
                    input.project_id,
                    input.parent_chat_id,
                    DelegationToolKind::Spawn.as_str(),
                    request_id,
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .db()?;
        if let Some((stored_digest, stored_json)) = existing {
            if stored_digest.as_slice() == digest.as_slice() {
                return Ok(CreateSubthreadOutcome::Replayed(stored_json));
            }
            return Err(DelegationStoreError::RequestIdConflict);
        }
    }

    let parent_exists: bool = transaction
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM chats WHERE project_id=?1 AND id=?2)",
            params![input.project_id, input.parent_chat_id],
            |row| row.get(0),
        )
        .db()?;
    if !parent_exists {
        return Err(DelegationStoreError::ParentNotFound);
    }

    let parent_meta: Option<(String, i64)> = transaction
        .query_row(
            "SELECT root_chat_id, depth FROM delegated_subthreads WHERE project_id=?1 AND child_chat_id=?2",
            params![input.project_id, input.parent_chat_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .db()?;
    let (root_chat_id, depth) = match parent_meta {
        Some((root, parent_depth)) => (root, parent_depth + 1),
        None => (input.parent_chat_id.to_owned(), 1),
    };
    if depth > MAX_DELEGATION_DEPTH {
        return Err(DelegationStoreError::CapDepth {
            limit: MAX_DELEGATION_DEPTH,
        });
    }

    let total_for_parent: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM delegated_subthreads WHERE project_id=?1 AND parent_chat_id=?2",
            params![input.project_id, input.parent_chat_id],
            |row| row.get(0),
        )
        .db()?;
    if total_for_parent >= MAX_SUBTHREADS_PER_PARENT {
        return Err(DelegationStoreError::CapLifetime {
            limit: MAX_SUBTHREADS_PER_PARENT,
            total: total_for_parent,
        });
    }

    let active_for_parent: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM delegated_subthreads
             WHERE project_id=?1 AND parent_chat_id=?2
               AND lifecycle IN ('queued','starting','running','waiting')",
            params![input.project_id, input.parent_chat_id],
            |row| row.get(0),
        )
        .db()?;
    if active_for_parent >= MAX_ACTIVE_CHILDREN_PER_PARENT {
        return Err(DelegationStoreError::CapActiveParent {
            limit: MAX_ACTIVE_CHILDREN_PER_PARENT,
            active: active_for_parent,
        });
    }

    let active_global: i64 = transaction
        .query_row(
            "SELECT COUNT(*) FROM delegated_subthreads
             WHERE lifecycle IN ('queued','starting','running','waiting')",
            [],
            |row| row.get(0),
        )
        .db()?;
    if active_global >= MAX_ACTIVE_DELEGATED_GLOBAL {
        return Err(DelegationStoreError::CapActiveGlobal {
            limit: MAX_ACTIVE_DELEGATED_GLOBAL,
            active: active_global,
        });
    }

    if input.workspace_mode == WorkspaceMode::Shared {
        let active_writer: bool = transaction
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM delegated_subthreads
                 WHERE project_id=?1 AND workspace_mode='shared'
                   AND lifecycle IN ('queued','starting','running','waiting'))",
                [input.project_id],
                |row| row.get(0),
            )
            .db()?;
        if active_writer {
            return Err(DelegationStoreError::WriterBusy);
        }
    }

    let project_chats: i64 = transaction
        .query_row(
            "SELECT chat_count FROM acp_project_usage WHERE project_id=?1",
            [input.project_id],
            |row| row.get(0),
        )
        .db()?;
    let store_chats: i64 = transaction
        .query_row(
            "SELECT chat_count FROM acp_store_usage WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .db()?;
    if project_chats >= LIMITS.durable.chats_per_project as i64
        || store_chats >= LIMITS.durable.chats_global as i64
    {
        return Err(DelegationStoreError::CapLifetime {
            limit: LIMITS.durable.chats_per_project as i64,
            total: project_chats,
        });
    }

    let ordinal: i64 = transaction
        .query_row(
            "SELECT COALESCE(MAX(ordinal),-1)+1 FROM chats WHERE project_id=?1",
            [input.project_id],
            |row| row.get(0),
        )
        .db()?;
    let child_chat_id = format!("sub-{}", Uuid::new_v4());
    transaction
        .execute(
            "INSERT INTO chats(id,project_id,ordinal,title,projection_revision,created_at,updated_at,title_source)
             VALUES (?1,?2,?3,?4,0,?5,?5,?6)",
            params![
                child_chat_id,
                input.project_id,
                ordinal,
                title,
                now,
                ChatTitleSource::User.as_str(),
            ],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE acp_project_usage SET chat_count=chat_count+1,revision=revision+1 WHERE project_id=?1",
            [input.project_id],
        )
        .db()?;
    transaction
        .execute(
            "UPDATE acp_store_usage SET chat_count=chat_count+1,revision=revision+1 WHERE singleton=1",
            [],
        )
        .db()?;
    transaction
        .execute(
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
                input.wait_reason.map(WaitReason::as_str),
                input.wake_mode.as_str(),
                input.initial_prompt,
                now,
            ],
        )
        .db()?;

    let created = CreatedSubthread {
        child_chat_id,
        root_chat_id,
        depth,
        created_at: now,
    };

    if let Some((request_id, digest)) = input.client_request {
        let result_json = build_request_result(&created);
        if result_json.len() > 16_384 {
            return Err(DelegationStoreError::InvalidInput(
                "Delegation request result exceeds 16 KiB limit".into(),
            ));
        }
        let cutoff = now.saturating_sub(REQUEST_RETENTION_MS);
        transaction
            .execute(
                "DELETE FROM delegation_requests
                 WHERE project_id=?1 AND parent_chat_id=?2 AND created_at < ?3",
                params![input.project_id, input.parent_chat_id, cutoff],
            )
            .db()?;
        transaction
            .execute(
                "INSERT INTO delegation_requests(
                   project_id,parent_chat_id,tool,client_request_id,args_sha256,result_json,created_at
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![
                    input.project_id,
                    input.parent_chat_id,
                    DelegationToolKind::Spawn.as_str(),
                    request_id,
                    digest.as_slice(),
                    result_json,
                    now,
                ],
            )
            .db()?;
        transaction
            .execute(
                "DELETE FROM delegation_requests
                 WHERE project_id=?1 AND parent_chat_id=?2
                   AND rowid NOT IN (
                     SELECT rowid FROM delegation_requests
                     WHERE project_id=?1 AND parent_chat_id=?2
                     ORDER BY created_at DESC, rowid DESC LIMIT ?3
                   )",
                params![
                    input.project_id,
                    input.parent_chat_id,
                    MAX_REQUESTS_PER_PARENT
                ],
            )
            .db()?;
    }

    transaction.commit().db()?;
    Ok(CreateSubthreadOutcome::Created(created))
}
