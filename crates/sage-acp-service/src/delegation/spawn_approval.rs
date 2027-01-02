//! Locked owner default F1: first-spawn approval ("Allow for this chat") and
//! unconditional approval for write-capable children in a shared workspace.

use std::collections::VecDeque;
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::sync::lock;
use sage_db::database::Database;
use sage_workbench_store::{
    DelegationStoreError, SubthreadState, SubthreadTransition, WaitReason, WorkspaceMode,
    get_delegated_subthread, move_subthread,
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
        let guard = lock(&self.approved_parents);
        !guard
            .iter()
            .any(|(p, c)| p == project_id && c == parent_chat_id)
    }

    pub(super) fn allow_for_chat(&self, project_id: &str, parent_chat_id: &str) {
        let mut guard = lock(&self.approved_parents);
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

pub(super) fn approve_spawn_in_store(
    database: &Database,
    policy: &SpawnApprovalPolicy,
    project_id: &str,
    parent_chat_id: &str,
    child_chat_id: &str,
    allow_for_chat: bool,
) -> Result<bool, DelegationError> {
    let summary = get_delegated_subthread(database, project_id, child_chat_id)
        .map_err(DelegationError::store_read)?
        .filter(|summary| summary.parent_chat_id == parent_chat_id)
        .ok_or_else(DelegationError::not_found)?;
    if summary.state != SubthreadState::Queued
        || summary.wait_reason != Some(WaitReason::SpawnApproval)
    {
        return Ok(false);
    }
    if allow_for_chat {
        policy.allow_for_chat(project_id, parent_chat_id);
    }
    let moved = move_subthread(
        database,
        project_id,
        child_chat_id,
        SubthreadTransition::new(&[SubthreadState::Queued], SubthreadState::Queued),
    )
    .map_err(|_| DelegationError::internal("Store write failed"))?;
    Ok(moved.is_some())
}

pub(super) fn map_store_error(error: DelegationStoreError) -> DelegationError {
    let (code, details) = match &error {
        DelegationStoreError::ParentNotFound => (DelegationErrorCode::ParentNotActive, None),
        DelegationStoreError::NotFound => (DelegationErrorCode::NotFound, None),
        DelegationStoreError::CapDepth { limit } => (
            DelegationErrorCode::CapDepth,
            Some(json!({ "limit": limit })),
        ),
        DelegationStoreError::CapActiveParent { limit, active } => (
            DelegationErrorCode::CapActiveParent,
            Some(json!({ "limit": limit, "active": active })),
        ),
        DelegationStoreError::CapActiveGlobal { limit, active } => (
            DelegationErrorCode::CapActiveGlobal,
            Some(json!({ "limit": limit, "active": active })),
        ),
        DelegationStoreError::CapLifetime { limit, total } => (
            DelegationErrorCode::CapLifetime,
            Some(json!({ "limit": limit, "total": total })),
        ),
        DelegationStoreError::StorageCapacity {
            resource, limit, ..
        } => (
            DelegationErrorCode::CapLifetime,
            Some(json!({ "resource": resource, "limit": limit })),
        ),
        DelegationStoreError::WriterBusy => (DelegationErrorCode::WriterBusy, None),
        DelegationStoreError::WorktreeUnavailable => {
            (DelegationErrorCode::WorktreeUnavailable, None)
        }
        DelegationStoreError::RequestIdConflict => (DelegationErrorCode::RequestIdConflict, None),
        DelegationStoreError::CursorExpired { reset_cursor } => {
            return DelegationError::new(
                DelegationErrorCode::CursorExpired,
                "Read cursor expired.",
            )
            .with_details(json!({ "resetCursor": reset_cursor }));
        }
        DelegationStoreError::InvalidInput(message) => {
            return DelegationError::invalid_arguments(message);
        }
        DelegationStoreError::Storage(_) => {
            return DelegationError::internal("Delegation store fault.");
        }
    };
    DelegationError {
        details,
        ..DelegationError::new(code, error.to_string())
    }
}
