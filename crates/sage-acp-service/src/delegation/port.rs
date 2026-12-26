use std::sync::{Arc, Mutex};

use super::runner::find_harness;
use super::supervisor_handle::DelegationHandle;
use super::supervisor_wait::{MAX_WAIT_SECS, WaitCancelToken};
use super::wire::{
    DelegationError, DelegationErrorCode, ListSubthreadsArgs, MAX_PROMPT_BYTES, ReadArgs, WaitArgs,
    WaitResult, allowed_child_access_modes, choice,
};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_db::database::Database;
use sage_workbench_store::{
    MAX_ACTIVE_CHILDREN_PER_PARENT, MAX_ACTIVE_DELEGATED_GLOBAL, MAX_DELEGATION_DEPTH,
    MAX_READ_OUTPUT_BYTES, MAX_SUBTHREADS_PER_PARENT, ReadSubthreadQuery, active_delegation_counts,
    chat_delegation_depth, chat_turn_snapshot, list_delegated_subthreads,
    read_delegated_subthread_paged,
};
use serde_json::{Value, json};

const MAX_LISTED_HARNESSES: usize = 16;
const MAX_LISTED_MODELS: usize = 64;
const DEFAULT_READ_MAX_BYTES: usize = 16_384;

pub struct ServiceAgentsPort {
    pub(super) database: Database,
    pub(super) owner: RuntimeOwner,
    pub(super) supervisor: DelegationHandle,
    pub(super) caller_access_mode: Arc<dyn Fn() -> SessionAccessMode + Send + Sync>,
    caller_active: Arc<dyn Fn() -> bool + Send + Sync>,
    pub(super) idempotency_lock: Mutex<()>,
    pub(super) tokio_handle: tokio::runtime::Handle,
}

impl ServiceAgentsPort {
    pub fn new(
        database: Database,
        owner: RuntimeOwner,
        supervisor: DelegationHandle,
        caller_access_mode: Arc<dyn Fn() -> SessionAccessMode + Send + Sync>,
        caller_active: Arc<dyn Fn() -> bool + Send + Sync>,
        tokio_handle: tokio::runtime::Handle,
    ) -> Self {
        Self {
            database,
            owner,
            supervisor,
            caller_access_mode,
            caller_active,
            idempotency_lock: Mutex::new(()),
            tokio_handle,
        }
    }

    pub(super) fn keys(&self) -> (&str, &str) {
        (self.owner.project_id.as_str(), self.owner.chat_id.as_str())
    }

    pub(super) fn ensure_caller_active(&self) -> Result<(), DelegationError> {
        if (self.caller_active)() {
            return Ok(());
        }
        Err(DelegationError::new(
            DelegationErrorCode::ParentNotActive,
            "Parent session is no longer active.",
        ))
    }

    pub(super) fn list_harnesses(&self) -> Result<Value, DelegationError> {
        let (project, parent) = self.keys();
        let mut harnesses = self.supervisor.harnesses();
        let snapshot = chat_turn_snapshot(&self.database, project, parent)?;
        let (active_for_caller, active_global) =
            active_delegation_counts(&self.database, project, parent)?;
        let caller = find_harness(&harnesses, snapshot.session_binding_id.as_deref());
        let caller_brand = caller.and_then(|harness| harness.brand);
        harnesses.truncate(MAX_LISTED_HARNESSES);
        let listed: Vec<_> = harnesses
            .iter()
            .map(|harness| {
                let models = &harness.models;
                json!({
                    "harnessId": harness.harness_id,
                    "brand": harness.brand,
                    "displayName": harness.display_name,
                    "status": "ready",
                    "defaultModelId": harness.default_model_id,
                    "models": models[..models.len().min(MAX_LISTED_MODELS)],
                    "capabilities": {
                        "activeTurnSteer": harness.active_turn_steer,
                        "images": harness.images,
                    },
                })
            })
            .collect();
        let access_mode = (self.caller_access_mode)();
        Ok(json!({
            "caller": {
                "chatId": parent,
                "depth": chat_delegation_depth(&self.database, project, parent),
                "harnessId": snapshot.session_binding_id,
                "brand": caller_brand,
                "modelId": snapshot.session_model_id,
                "accessMode": access_mode.as_str(),
            },
            "limits": {
                "maxDepth": MAX_DELEGATION_DEPTH,
                "maxActivePerParent": MAX_ACTIVE_CHILDREN_PER_PARENT,
                "maxActiveGlobal": MAX_ACTIVE_DELEGATED_GLOBAL,
                "maxLifetimePerParent": MAX_SUBTHREADS_PER_PARENT,
                "activeForCaller": active_for_caller,
                "activeGlobal": active_global,
                "readMaxBytes": MAX_READ_OUTPUT_BYTES,
                "waitMaxSecs": MAX_WAIT_SECS,
                "promptMaxBytes": MAX_PROMPT_BYTES,
            },
            "accessModes": allowed_child_access_modes(access_mode),
            "workspaceModes": ["readOnly", "shared"],
            "harnesses": listed,
        }))
    }

    pub(super) fn list_subthreads(
        &self,
        args: ListSubthreadsArgs,
    ) -> Result<Value, DelegationError> {
        let active_only = choice("filter", args.filter.as_deref(), |raw| match raw {
            "all" => Some(false),
            "active" => Some(true),
            _ => None,
        })?
        .unwrap_or(false);
        let harnesses = self.supervisor.harnesses();
        let (project, parent) = self.keys();
        let children =
            list_delegated_subthreads(&self.database, project, Some(parent), active_only)?;
        let children = children
            .into_iter()
            .map(|child| self.supervisor.view(child, &harnesses));
        Ok(json!({ "subthreads": children.collect::<Vec<_>>() }))
    }

    pub(super) fn read_subthread(&self, args: ReadArgs) -> Result<Value, DelegationError> {
        const INCLUDABLE: [&str; 4] = ["answer", "events", "files", "artifacts"];
        let wanted = args.include.as_deref();
        if let Some(other) = wanted
            .into_iter()
            .flatten()
            .find(|item| !INCLUDABLE.contains(&item.as_str()))
        {
            return Err(DelegationError::unknown("include value", other));
        }
        let includes =
            |part: &str| wanted.is_none_or(|items| items.iter().any(|item| item == part));
        let (project_id, parent_chat_id) = self.keys();
        let read = read_delegated_subthread_paged(
            &self.database,
            ReadSubthreadQuery {
                project_id,
                parent_chat_id,
                child_chat_id: &args.subthread_id,
                cursor: args.cursor.as_deref(),
                max_bytes: args.max_bytes.unwrap_or(DEFAULT_READ_MAX_BYTES),
                include_answer: includes("answer"),
                include_events: includes("events"),
                include_files: includes("files"),
            },
        )?;
        let acknowledged = read.summary.acked_generation;
        let harnesses = self.supervisor.harnesses();
        Ok(json!({
            "subthread": self.supervisor.view(read.summary, &harnesses),
            "answer": read.answer,
            "events": read.events,
            "nextCursor": read.next_cursor,
            "hasMore": read.has_more,
            "changedFiles": read.changed_files,
            "artifacts": [],
            "provenance": "peerAgentOutput",
            "receipt": { "acknowledgedGeneration": acknowledged },
        }))
    }

    pub(super) fn wait(
        &self,
        args: &WaitArgs,
        disconnect: &WaitCancelToken,
    ) -> Result<WaitResult, DelegationError> {
        let (project, parent) = self.keys();
        let waited = self.supervisor.wait_for(project, parent, args, disconnect);
        self.tokio_handle.block_on(waited)
    }
}
