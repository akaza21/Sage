//! Locked owner default F1: first-spawn approval ("Allow for this chat") and
//! unconditional approval for write-capable children in a shared workspace.

use std::collections::VecDeque;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::time::now_millis;
use sage_db::database::Database;
use sage_workbench_store::{
    DelegationStoreError, SubthreadState, TransitionRequest, WaitReason, WorkspaceMode,
    get_delegated_subthread, transition_subthread_state,
};
use serde_json::json;

use super::wire::{DelegationError, DelegationErrorCode};

const MAX_APPROVED_PARENTS: usize = 512;

pub(super) struct SpawnApprovalPolicy {
    required: AtomicBool,
    approved_parents: Mutex<VecDeque<(String, String)>>,
}

impl Default for SpawnApprovalPolicy {
    fn default() -> Self {
        Self {
            required: AtomicBool::new(true),
            approved_parents: Mutex::new(VecDeque::new()),
        }
    }
}

impl SpawnApprovalPolicy {
    pub(super) fn set_required(&self, required: bool) {
        self.required.store(required, Ordering::Release);
    }

    pub(super) fn requires_approval(
        &self,
        project_id: &str,
        parent_chat_id: &str,
        workspace_mode: WorkspaceMode,
        access_mode: SessionAccessMode,
    ) -> bool {
        if !self.required.load(Ordering::Acquire) {
            return false;
        }
        let is_shared_write = workspace_mode == WorkspaceMode::Shared
            && !matches!(
                access_mode,
                SessionAccessMode::ReadOnly | SessionAccessMode::Plan
            );
        if is_shared_write {
            return true;
        }
        let guard = self
            .approved_parents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !guard
            .iter()
            .any(|(p, c)| p == project_id && c == parent_chat_id)
    }

    pub(super) fn allow_for_chat(&self, project_id: &str, parent_chat_id: &str) {
        let mut guard = self
            .approved_parents
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(pos) = guard
            .iter()
            .position(|(p, c)| p == project_id && c == parent_chat_id)
        {
            guard.remove(pos);
        }
        guard.push_back((project_id.to_owned(), parent_chat_id.to_owned()));
        while guard.len() > MAX_APPROVED_PARENTS {
            guard.pop_front();
        }
    }
}

pub(super) fn spawn_wait_reason(
    policy: &SpawnApprovalPolicy,
    project_id: &str,
    parent_chat_id: &str,
    workspace_mode: WorkspaceMode,
    access_mode: SessionAccessMode,
) -> Option<WaitReason> {
    policy
        .requires_approval(project_id, parent_chat_id, workspace_mode, access_mode)
        .then_some(WaitReason::SpawnApproval)
}

pub(super) fn approve_spawn_in_store(
    database: &Database,
    policy: &SpawnApprovalPolicy,
    project_id: &str,
    parent_chat_id: &str,
    child_chat_id: &str,
    allow_for_chat: bool,
) -> Result<bool, DelegationError> {
    let Some(summary) = get_delegated_subthread(database, project_id, child_chat_id)
        .map_err(|_| DelegationError::new(DelegationErrorCode::Internal, "Store read failed"))?
        .filter(|s| s.parent_chat_id == parent_chat_id)
    else {
        return Err(DelegationError::new(
            DelegationErrorCode::NotFound,
            "Sub-agent not found",
        ));
    };
    if summary.state != SubthreadState::Queued
        || summary.wait_reason != Some(WaitReason::SpawnApproval)
    {
        return Ok(false);
    }
    if allow_for_chat {
        policy.allow_for_chat(project_id, parent_chat_id);
    }
    let out = transition_subthread_state(
        database,
        TransitionRequest {
            project_id,
            child_chat_id,
            allowed_from: &[SubthreadState::Queued],
            to_state: SubthreadState::Queued,
            state_reason: None,
            wait_reason: None,
            increment_settle_generation: false,
            progress_at_ms: Some(now_millis()),
        },
    )
    .map_err(|_| DelegationError::new(DelegationErrorCode::Internal, "Store write failed"))?;
    Ok(out.applied)
}

pub(super) fn map_store_error(err: DelegationStoreError) -> DelegationError {
    match err {
        DelegationStoreError::ParentNotFound => {
            DelegationError::new(DelegationErrorCode::ParentNotActive, err.to_string())
        }
        DelegationStoreError::NotFound => {
            DelegationError::new(DelegationErrorCode::NotFound, err.to_string())
        }
        DelegationStoreError::CapDepth { limit } => {
            DelegationError::new(DelegationErrorCode::CapDepth, err.to_string())
                .with_details(json!({ "limit": limit }))
        }
        DelegationStoreError::CapActiveParent { limit, active } => {
            DelegationError::new(DelegationErrorCode::CapActiveParent, err.to_string())
                .with_details(json!({ "limit": limit, "active": active }))
        }
        DelegationStoreError::CapActiveGlobal { limit, active } => {
            DelegationError::new(DelegationErrorCode::CapActiveGlobal, err.to_string())
                .with_details(json!({ "limit": limit, "active": active }))
        }
        DelegationStoreError::CapLifetime { limit, total } => {
            DelegationError::new(DelegationErrorCode::CapLifetime, err.to_string())
                .with_details(json!({ "limit": limit, "total": total }))
        }
        DelegationStoreError::WriterBusy => {
            DelegationError::new(DelegationErrorCode::WriterBusy, err.to_string())
        }
        DelegationStoreError::WorktreeUnavailable => {
            DelegationError::new(DelegationErrorCode::WorktreeUnavailable, err.to_string())
        }
        DelegationStoreError::RequestIdConflict => {
            DelegationError::new(DelegationErrorCode::RequestIdConflict, err.to_string())
        }
        DelegationStoreError::CursorExpired { reset_cursor } => {
            DelegationError::new(DelegationErrorCode::CursorExpired, "Read cursor expired.")
                .with_details(json!({ "resetCursor": reset_cursor }))
        }
        DelegationStoreError::InvalidInput(msg) => DelegationError::invalid_arguments(msg),
        DelegationStoreError::Storage(_) => {
            DelegationError::new(DelegationErrorCode::Internal, "Delegation store fault.")
        }
    }
}
