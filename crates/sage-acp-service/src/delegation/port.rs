use std::sync::{Arc, Mutex};

use super::mcp::AgentsOrchestrationPort;
use super::port_ops::{
    PortContext, cancel_subthread_impl, map_store_error, message_subthread_impl,
    spawn_subthread_impl,
};
use super::runner::AdmittedHarness;
use super::supervisor_handle::DelegationHandle;
use super::supervisor_wait::{WaitCancelToken, resolve_display};
use super::wire::{
    CallerInfo, CancelArgs, CancelResult, CapabilitiesResult, DelegationError, DelegationErrorCode,
    DelegationLimitsView, HarnessCapabilityEntry, HarnessModelEntry, HarnessRuntimeCapabilities,
    ListSubthreadsArgs, ListSubthreadsResult, MAX_PROMPT_BYTES, MessageArgs, MessageResult,
    ReadArgs, ReadReceiptView, ReadResult, SpawnArgs, SpawnResult, SubthreadView, WaitArgs,
    WaitResult, allowed_child_access_modes, summary_to_view,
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
    database: Database,
    owner: RuntimeOwner,
    supervisor: DelegationHandle,
    caller_access_mode: Arc<dyn Fn() -> SessionAccessMode + Send + Sync>,
    caller_active: Arc<dyn Fn() -> bool + Send + Sync>,
    idempotency_lock: Mutex<()>,
    tokio_handle: tokio::runtime::Handle,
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

    fn current_access_mode(&self) -> SessionAccessMode {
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

    fn harnesses(&self) -> Vec<AdmittedHarness> {
        self.supervisor
            .runner()
            .map(|r| r.admitted_harnesses())
            .unwrap_or_default()
    }

    fn context(&self) -> PortContext<'_> {
        PortContext {
            database: &self.database,
            project_id: self.owner.project_id.as_str(),
            parent_chat_id: self.owner.chat_id.as_str(),
            caller_access_mode: self.current_access_mode(),
            supervisor: &self.supervisor,
            tokio_handle: &self.tokio_handle,
            harnesses: self.harnesses(),
        }
    }

    fn view_for(
        &self,
        summary: sage_workbench_store::DelegatedSubthreadSummary,
        harnesses: &[AdmittedHarness],
    ) -> SubthreadView {
        let stalled = self.supervisor.is_stalled(&summary.child_chat_id);
        let (brand, model_name) =
            resolve_display(&summary.binding_id, &summary.model_id, harnesses);
        summary_to_view(summary, brand, model_name, stalled)
    }
}

impl AgentsOrchestrationPort for ServiceAgentsPort {
    fn list_harnesses(&self) -> Result<CapabilitiesResult, DelegationError> {
        self.ensure_caller_active()?;
        let project_id = self.owner.project_id.as_str();
        let parent_chat_id = self.owner.chat_id.as_str();
        let harnesses = self.harnesses();
        let snap =
            chat_turn_snapshot(&self.database, project_id, parent_chat_id).map_err(|_| {
                DelegationError::new(DelegationErrorCode::Internal, "Store read failed")
            })?;
        let depth = chat_delegation_depth(&self.database, project_id, parent_chat_id);
        let (active_for_caller, active_global) =
            active_delegation_counts(&self.database, project_id, parent_chat_id).map_err(|_| {
                DelegationError::new(DelegationErrorCode::Internal, "Store read failed")
            })?;
        let caller_brand = snap
            .session_binding_id
            .as_deref()
            .and_then(|id| harnesses.iter().find(|h| h.harness_id == id))
            .and_then(|h| h.brand);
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
                access_mode: super::access_mode_wire(access_mode).to_owned(),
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
        spawn_subthread_impl(self.context(), args)
    }

    fn message_subthread(&self, args: MessageArgs) -> Result<MessageResult, DelegationError> {
        self.ensure_caller_active()?;
        let _guard = args.client_request_id.as_ref().map(|_| {
            self.idempotency_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        });
        message_subthread_impl(self.context(), args)
    }

    fn list_subthreads(
        &self,
        args: ListSubthreadsArgs,
    ) -> Result<ListSubthreadsResult, DelegationError> {
        self.ensure_caller_active()?;
        let active_only = match args.filter.as_deref().unwrap_or("all") {
            "all" => false,
            "active" => true,
            other => {
                return Err(DelegationError::invalid_arguments(format!(
                    "Invalid filter '{other}'"
                )));
            }
        };
        let harnesses = self.harnesses();
        let rows = list_delegated_subthreads(
            &self.database,
            self.owner.project_id.as_str(),
            Some(self.owner.chat_id.as_str()),
            active_only,
        )
        .map_err(|_| DelegationError::new(DelegationErrorCode::Internal, "Store read failed"))?;
        Ok(ListSubthreadsResult {
            subthreads: rows
                .into_iter()
                .map(|s| self.view_for(s, &harnesses))
                .collect(),
        })
    }

    fn read_subthread(&self, args: ReadArgs) -> Result<ReadResult, DelegationError> {
        self.ensure_caller_active()?;
        let (inc_answer, inc_events, inc_files, inc_artifacts) = match args.include.as_deref() {
            None => (true, true, true, true),
            Some(items) => {
                let mut flags = (false, false, false, false);
                for item in items {
                    match item.as_str() {
                        "answer" => flags.0 = true,
                        "events" => flags.1 = true,
                        "files" => flags.2 = true,
                        "artifacts" => flags.3 = true,
                        other => {
                            return Err(DelegationError::invalid_arguments(format!(
                                "Invalid include value '{other}'"
                            )));
                        }
                    }
                }
                flags
            }
        };
        let read = read_delegated_subthread_paged(
            &self.database,
            ReadSubthreadQuery {
                project_id: self.owner.project_id.as_str(),
                parent_chat_id: self.owner.chat_id.as_str(),
                child_chat_id: &args.subthread_id,
                cursor: args.cursor.as_deref(),
                max_bytes: args.max_bytes.unwrap_or(DEFAULT_READ_MAX_BYTES),
                include_answer: inc_answer,
                include_events: inc_events,
                include_files: inc_files,
                include_artifacts: inc_artifacts,
                artifacts: Vec::new(),
            },
        )
        .map_err(map_store_error)?;
        let harnesses = self.harnesses();
        Ok(ReadResult {
            subthread: self.view_for(read.summary, &harnesses),
            answer: read.answer,
            events: read.events,
            next_cursor: read.next_cursor,
            has_more: read.has_more,
            changed_files: read.changed_files,
            artifacts: read.artifacts,
            provenance: "peerAgentOutput".into(),
            receipt: ReadReceiptView {
                acknowledged_generation: read.acknowledged_generation,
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
        let _guard = args.client_request_id.as_ref().map(|_| {
            self.idempotency_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        });
        cancel_subthread_impl(self.context(), args)
    }
}
