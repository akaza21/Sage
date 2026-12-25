use std::sync::{Arc, Mutex};

use super::mcp::AgentsOrchestrationPort;
use super::runner::find_harness;
use super::spawn_approval::map_store_error;
use super::supervisor_handle::DelegationHandle;
use super::supervisor_wait::WaitCancelToken;
use super::wire::{
    CallerInfo, CancelArgs, CancelResult, CapabilitiesResult, DelegationError, DelegationErrorCode,
    DelegationLimitsView, HarnessCapabilityEntry, HarnessModelEntry, HarnessRuntimeCapabilities,
    ListSubthreadsArgs, ListSubthreadsResult, MAX_PROMPT_BYTES, MessageArgs, MessageResult,
    ReadArgs, ReadReceiptView, ReadResult, SpawnArgs, SpawnResult, WaitArgs, WaitResult,
    allowed_child_access_modes,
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

const MAX_LISTED_HARNESSES: usize = 16;
const MAX_LISTED_MODELS: usize = 64;
const WAIT_MAX_SECS: u64 = 30;
const DEFAULT_READ_MAX_BYTES: usize = 16_384;

pub struct ServiceAgentsPort {
    pub(super) database: Database,
    pub(super) owner: RuntimeOwner,
    pub(super) supervisor: DelegationHandle,
    pub(super) caller_access_mode: Arc<dyn Fn() -> SessionAccessMode + Send + Sync>,
    pub(super) caller_active: Arc<dyn Fn() -> bool + Send + Sync>,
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

    pub(super) fn current_access_mode(&self) -> SessionAccessMode {
        (self.caller_access_mode)()
    }

    fn ensure_caller_active(&self) -> Result<(), DelegationError> {
        if !(self.caller_active)() {
            return Err(DelegationError::new(
                DelegationErrorCode::ParentNotActive,
                "Parent session is no longer active.",
            ));
        }
        Ok(())
    }
}

impl AgentsOrchestrationPort for ServiceAgentsPort {
    fn list_harnesses(&self) -> Result<CapabilitiesResult, DelegationError> {
        self.ensure_caller_active()?;
        let project_id = self.owner.project_id.as_str();
        let parent_chat_id = self.owner.chat_id.as_str();
        let harnesses = self.supervisor.harnesses();
        let snap = chat_turn_snapshot(&self.database, project_id, parent_chat_id)
            .map_err(DelegationError::store_read)?;
        let depth = chat_delegation_depth(&self.database, project_id, parent_chat_id);
        let (active_for_caller, active_global) =
            active_delegation_counts(&self.database, project_id, parent_chat_id)
                .map_err(DelegationError::store_read)?;
        let caller_brand = find_harness(&harnesses, snap.session_binding_id.as_deref())
            .and_then(|harness| harness.brand);
        let listed = harnesses
            .into_iter()
            .take(MAX_LISTED_HARNESSES)
            .map(|h| HarnessCapabilityEntry {
                harness_id: h.harness_id,
                brand: h.brand,
                display_name: h.display_name,
                status: "ready".into(),
                default_model_id: h.default_model_id,
                models: h
                    .models
                    .into_iter()
                    .take(MAX_LISTED_MODELS)
                    .map(|m| HarnessModelEntry {
                        model_id: m.model_id,
                        display_name: m.display_name,
                        efforts: m.efforts,
                        is_default: m.is_default,
                    })
                    .collect(),
                capabilities: HarnessRuntimeCapabilities {
                    active_turn_steer: h.active_turn_steer,
                    images: h.images,
                },
            })
            .collect();
        let access_mode = self.current_access_mode();
        Ok(CapabilitiesResult {
            caller: CallerInfo {
                chat_id: parent_chat_id.to_owned(),
                depth,
                harness_id: snap.session_binding_id,
                brand: caller_brand,
                model_id: snap.session_model_id,
                access_mode: access_mode.as_str().to_owned(),
            },
            limits: DelegationLimitsView {
                max_depth: MAX_DELEGATION_DEPTH,
                max_active_per_parent: MAX_ACTIVE_CHILDREN_PER_PARENT,
                max_active_global: MAX_ACTIVE_DELEGATED_GLOBAL,
                max_lifetime_per_parent: MAX_SUBTHREADS_PER_PARENT,
                active_for_caller,
                active_global,
                read_max_bytes: MAX_READ_OUTPUT_BYTES,
                wait_max_secs: WAIT_MAX_SECS,
                prompt_max_bytes: MAX_PROMPT_BYTES,
            },
            access_modes: allowed_child_access_modes(access_mode),
            workspace_modes: vec!["readOnly".into(), "shared".into()],
            harnesses: listed,
        })
    }

    fn spawn_subthread(&self, args: SpawnArgs) -> Result<SpawnResult, DelegationError> {
        self.ensure_caller_active()?;
        self.spawn(args)
    }

    fn message_subthread(&self, args: MessageArgs) -> Result<MessageResult, DelegationError> {
        self.ensure_caller_active()?;
        self.message(args)
    }

    fn list_subthreads(
        &self,
        args: ListSubthreadsArgs,
    ) -> Result<ListSubthreadsResult, DelegationError> {
        self.ensure_caller_active()?;
        let active_only = match args.filter.as_deref().unwrap_or("all") {
            "all" => false,
            "active" => true,
            other => return Err(DelegationError::unknown("filter", other)),
        };
        let harnesses = self.supervisor.harnesses();
        let rows = list_delegated_subthreads(
            &self.database,
            self.owner.project_id.as_str(),
            Some(self.owner.chat_id.as_str()),
            active_only,
        )
        .map_err(DelegationError::store_read)?;
        Ok(ListSubthreadsResult {
            subthreads: rows
                .into_iter()
                .map(|s| self.supervisor.view(s, &harnesses))
                .collect(),
        })
    }

    fn read_subthread(&self, args: ReadArgs) -> Result<ReadResult, DelegationError> {
        self.ensure_caller_active()?;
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
        let read = read_delegated_subthread_paged(
            &self.database,
            ReadSubthreadQuery {
                project_id: self.owner.project_id.as_str(),
                parent_chat_id: self.owner.chat_id.as_str(),
                child_chat_id: &args.subthread_id,
                cursor: args.cursor.as_deref(),
                max_bytes: args.max_bytes.unwrap_or(DEFAULT_READ_MAX_BYTES),
                include_answer: includes("answer"),
                include_events: includes("events"),
                include_files: includes("files"),
            },
        )
        .map_err(map_store_error)?;
        let harnesses = self.supervisor.harnesses();
        let acknowledged_generation = read.summary.acked_generation;
        Ok(ReadResult {
            subthread: self.supervisor.view(read.summary, &harnesses),
            answer: read.answer,
            events: read.events,
            next_cursor: read.next_cursor,
            has_more: read.has_more,
            changed_files: read.changed_files,
            artifacts: Vec::new(),
            provenance: "peerAgentOutput".into(),
            receipt: ReadReceiptView {
                acknowledged_generation,
            },
        })
    }

    fn wait_subthread(
        &self,
        args: WaitArgs,
        disconnect: Arc<WaitCancelToken>,
    ) -> Result<WaitResult, DelegationError> {
        self.ensure_caller_active()?;
        self.tokio_handle.block_on(self.supervisor.wait_for(
            self.owner.project_id.as_str(),
            self.owner.chat_id.as_str(),
            &args,
            disconnect,
        ))
    }

    fn cancel_subthread(&self, args: CancelArgs) -> Result<CancelResult, DelegationError> {
        self.ensure_caller_active()?;
        self.cancel(args)
    }
}
