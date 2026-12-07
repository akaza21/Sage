pub mod prompt_files;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use crate::{
    ipc::IntentSnapshot,
    service::registry::{AdmittedBindingRecord, BindingRegistry, RegistryUnavailable},
};
use sage_acp_protocol::{
    contract::{ProjectGeneration, SageChatId, SageProjectId},
    intent::{BindingId, PageCursor},
    page_admission::{PageAdmissionError, PageReadAdmission, PageReadLease},
};
use sage_acp_runtime::{
    BoundedThread, JournalHandle, ProjectionNotifier, ProjectionPublisher, SessionCoordinator,
    ThreadWaitError,
};
use sage_acp_store::{
    projection::AcpChatPage,
    store::{StoreError, load_chat_page},
};
use sage_db::database::Database;

use sage_acp_core::errors::SessionControlError;
#[cfg(any(test, feature = "test-support"))]
use sage_binding_codex::CodexBindingRegistration;

#[cfg(all(any(test, feature = "test-support"), windows))]
use sage_acp_core::adapter::AdapterRuntimeError;
#[cfg(all(any(test, feature = "test-support"), windows))]
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};
#[cfg(all(any(test, feature = "test-support"), windows))]
use sage_binding_codex::{CodexProjectRootAuthority, CodexRuntime};

pub mod background_terminals;
mod bootstrap;
pub mod browser_attached;
mod browser_attachment;
#[cfg(windows)]
mod browser_mcp;
pub mod browser_permission;
mod browser_shutdown;
#[cfg(all(windows, feature = "fixture"))]
mod characterization;
mod codex_auth;
mod codex_discovery;
mod codex_launch_failure;
mod codex_live;
mod codex_operation;
mod configuration;
mod debug;
mod intent_snapshot;
mod live_lanes;
mod live_routes;
mod lost_children;
mod page_bytes;
pub use live_lanes::{ChatRuntimeRelease, LIVE_RUNTIME_LANES, explicit_close_deadline};
mod permission;
#[cfg(all(test, feature = "fixture"))]
pub(crate) use permission::tests::support::{
    admit_permission_request, service_with_pending_requests,
};
mod session;
mod session_close;
pub use permission::PermissionDecisionIntent;
pub mod file_rewind;
mod file_snapshot;
pub use file_snapshot::verify_current_owner;
pub mod catalog_capabilities;
mod chat_fork;
mod child_transcript;
mod goal;
pub mod handoff_context;
mod harness_access;
pub use harness_access::HarnessTurnAccess;
mod native_import;
mod native_read;
mod project_switch;
pub use child_transcript::{ChildTranscriptRead, ChildTranscriptReadError};
pub use native_import::{ImportLister, ImportedHistory, ListedSessions};
pub mod registry;
pub mod renderer_recreation;
pub mod renderer_recreation_orchestrator;
pub mod renderer_recreation_packet;
#[cfg(any(debug_assertions, feature = "diagnostics"))]
pub mod runtime_identity;
mod runtime_slot;
mod session_config;
pub use session_config::QueueError;
mod mcp;
mod session_control;
mod session_surface;
mod turn_undo;
pub use turn_undo::UndoneRelaunchError;
mod session_error;
mod slash_commands;
pub mod usage;
pub use session_error::{CodexSessionError, SessionDispatchError};
mod host;
pub mod project_roots;
mod shutdown;
pub mod standard_auth;
#[cfg(any(test, feature = "test-support"))]
mod test_hooks;
#[cfg(windows)]
pub use browser_mcp::session_state as browser_mcp_session_state;
pub use host::{AcpHost, AcpHostError, HostFuture, McpListenerGuard};
#[cfg(any(test, feature = "test-support"))]
pub use test_hooks::PreparedActivationProbe;

#[cfg(all(windows, feature = "fixture"))]
pub use characterization::{
    BINDING_DIGEST_HEX as CHARACTERIZATION_BINDING_DIGEST,
    BINDING_ID as CHARACTERIZATION_BINDING_ID, CharacterizationArtifact, CharacterizationBinding,
    CharacterizationCase, CharacterizationError,
};
pub use codex_auth::{
    CodexAuthAction, CodexAuthDeadline, CodexAuthManager, NativeApiKey, PreparedCodexAuth,
};
use codex_discovery::CodexDiscoveryManager;
pub use codex_discovery::{CodexDiscoveryDeadline, CodexDiscoveryRunError};
pub use codex_launch_failure::CodexLaunchSetupError;
use configuration::ServiceConfiguration;
pub use configuration::ServiceHostConfig;
use intent_snapshot::load_intent_snapshot;
pub use renderer_recreation::RendererRecreationUsage;

use page_bytes::PageBytes;
#[cfg(any(debug_assertions, feature = "diagnostics"))]
use runtime_identity::CodexRuntimeIdentityLedger;
use runtime_slot::RuntimeSlot;

pub struct AcpService {
    pub file_stages: Arc<Mutex<crate::attached_context::files::FileStages>>,
    pub file_stage_reader: Arc<tokio::sync::Mutex<()>>,
    database: Database,
    journal: JournalHandle,
    journal_thread: Mutex<Option<BoundedThread>>,
    session_starts: SessionCoordinator,
    lanes: Box<[live_lanes::LiveLane]>,
    idle_release: live_lanes::IdleRelease,
    publisher: Arc<dyn ProjectionPublisher>,
    notifier: Option<Arc<ProjectionNotifier>>,
    page_reads: PageReadAdmission,
    browser_permissions: Mutex<
        std::collections::HashMap<
            sage_acp_protocol::contract::SageServerRequestId,
            browser_permission::PendingBrowserPermission,
        >,
    >,
    browser_attachments: sage_browser::attachment::BrowserAttachments,
    host: Option<Arc<dyn AcpHost>>,
    agents_mcp: AtomicBool,
    browser_enabled: AtomicBool,
    registry: Arc<BindingRegistry>,
    title_admission: Arc<sage_acp_core::title_admission::TitleAdmission>,
    title_settings: Option<sage_acp_runtime::chat_title::TitleSettings>,
    codex_gate: Arc<codex_operation::CodexOperationGate>,
    codex_discovery: Arc<CodexDiscoveryManager>,
    codex_auth: Arc<CodexAuthManager>,
    codex_shared_hosts: Arc<codex_live::CodexSharedHostPool>,
    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    codex_runtime_identity: Arc<CodexRuntimeIdentityLedger>,
    #[cfg(test)]
    codex_runtime_release_fail_once: AtomicBool,
    #[cfg(any(test, feature = "test-support"))]
    lane_busy_refusals: std::sync::atomic::AtomicUsize,
    #[cfg(any(test, feature = "test-support"))]
    control_running_refusals: std::sync::atomic::AtomicUsize,
    #[cfg(any(test, feature = "test-support"))]
    yield_lane_on_busy: AtomicBool,
    #[cfg(test)]
    codex_runtime_release_fail_always: AtomicBool,
    #[cfg(all(windows, feature = "fixture"))]
    characterization: Option<CharacterizationBinding>,
    #[cfg(all(test, windows))]
    last_shutdown_stage: Mutex<&'static str>,
    #[cfg(all(test, windows))]
    last_cancel_stage: Mutex<&'static str>,
    #[cfg(test)]
    runtime_port_finish_park_failure: Mutex<bool>,
}

impl AcpService {
    #[cfg(all(test, windows))]
    pub fn last_shutdown_stage(&self) -> &'static str {
        *self
            .last_shutdown_stage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(all(test, windows))]
    pub fn last_cancel_stage(&self) -> &'static str {
        *self
            .last_cancel_stage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(all(test, windows))]
    fn record_shutdown_stage(&self, stage: &'static str) {
        *self
            .last_shutdown_stage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = stage;
    }

    #[cfg(all(test, windows))]
    pub(super) fn record_cancel_stage(&self, stage: &'static str) {
        *self
            .last_cancel_stage
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = stage;
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn codex_registration(&self) -> CodexBindingRegistration {
        self.registry.codex_admission().clone()
    }

    pub fn database(&self) -> &Database {
        &self.database
    }

    pub fn binding_registry(&self) -> &Arc<BindingRegistry> {
        &self.registry
    }

    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub fn codex_runtime(
        &self,
        project_root: CodexProjectRootAuthority,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Result<CodexRuntime, AdapterRuntimeError> {
        let binding = self
            .refresh_codex_binding()
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        CodexRuntime::from_admitted_binding(
            Arc::clone(
                binding
                    .codex_binding()
                    .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?,
            ),
            project_root,
            runtime_epoch,
            session_id,
        )
        .inspect_err(|_| {
            self.registry.codex_admission().invalidate_drift();
        })
    }

    pub fn codex_discovery_manager(&self) -> Arc<CodexDiscoveryManager> {
        Arc::clone(&self.codex_discovery)
    }

    pub fn codex_auth_manager(&self) -> Arc<CodexAuthManager> {
        Arc::clone(&self.codex_auth)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn hold_live_operation_for_test(&self) -> impl Sized {
        let prepared = self
            .codex_gate
            .prepare_live()
            .expect("a fresh gate admits one live operation");
        self.codex_gate
            .begin(&prepared)
            .expect("a prepared live operation begins")
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn accepts_codex_binding(&self, requested: &BindingId) -> bool {
        self.refresh_codex_binding()
            .is_ok_and(|binding| binding.binding_id() == requested.as_str())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn refresh_codex_binding(
        &self,
    ) -> Result<AdmittedBindingRecord<'_>, sage_binding_codex::CodexAdmissionUnavailable> {
        self.registry
            .resolve(self.registry.codex().binding_id())
            .map_err(|error| match error {
                RegistryUnavailable::Admission(reason) => reason,
                RegistryUnavailable::UnknownBinding => {
                    sage_binding_codex::CodexAdmissionUnavailable::IndependentAdmission
                }
            })
            .inspect_err(|_| {
                self.codex_discovery.invalidate();
                self.codex_auth.invalidate();
            })
    }

    pub fn resolve_session_binding(
        &self,
        requested: &BindingId,
    ) -> Result<AdmittedBindingRecord<'_>, RegistryUnavailable> {
        self.session_operation_binding(requested)?;
        self.registry
            .resolve(requested.as_str())
            .inspect_err(|error| {
                if matches!(
                    error,
                    RegistryUnavailable::Admission(
                        sage_binding_codex::CodexAdmissionUnavailable::Drift
                    )
                ) {
                    self.codex_discovery.invalidate();
                    self.codex_auth.invalidate();
                }
            })
    }

    fn session_operation_binding(
        &self,
        requested: &BindingId,
    ) -> Result<&crate::service::registry::BindingRecord, RegistryUnavailable> {
        let binding = self.registry.route(requested.as_str())?;
        binding
            .session_operations_enabled()
            .then_some(binding)
            .ok_or(RegistryUnavailable::UnknownBinding)
    }

    pub fn dispatch_session_turn(
        &self,
        binding_id: &BindingId,
        intent: sage_acp_runtime::HostPromptIntent,
    ) -> Result<
        sage_acp_runtime::HostOutcome,
        sage_acp_core::prompt_send::PromptSendError<SessionDispatchError>,
    > {
        self.resolve_session_binding(binding_id)
            .map_err(|_| {
                sage_acp_core::prompt_send::PromptSendError::not_started(
                    SessionDispatchError::Binding,
                )
            })?
            .dispatch_turn(self, intent)
            .map_err(|failure| failure.map(SessionDispatchError::Operation))
    }

    pub fn dispatch_session_cancel(
        &self,
        binding_id: &BindingId,
        intent: sage_acp_runtime::HostCancelIntent,
    ) -> Result<sage_acp_runtime::HostOutcome, SessionDispatchError> {
        self.session_operation_binding(binding_id)
            .map_err(|_| SessionDispatchError::Binding)?
            .dispatch_cancel(self, intent)
            .map_err(SessionDispatchError::Operation)
    }

    pub fn reserve_page_read(
        &self,
        project_id: &SageProjectId,
        chat_id: &SageChatId,
    ) -> Result<PageReadLease, PageAdmissionError> {
        self.page_reads.try_acquire(project_id, chat_id)
    }

    pub fn load_chat_page(
        &self,
        project_id: SageProjectId,
        chat_id: SageChatId,
        cursor: Option<PageCursor>,
    ) -> Result<AcpChatPage, StoreError> {
        sage_core::blocking::in_place(|| {
            let mut page = load_chat_page(
                &self.database.read_connection(),
                project_id.clone(),
                chat_id.clone(),
                cursor.clone(),
            )?;
            self.compose_session_config(&mut page)?;
            let mut size = PageBytes::measure(&page)?;
            if let Some(reserve) = session_config::config_reserve(&mut page, &size)? {
                page = sage_acp_store::store::load_chat_page_reserving(
                    &self.database.read_connection(),
                    project_id,
                    chat_id,
                    cursor,
                    reserve,
                )?;
                self.compose_session_config(&mut page)?;
                size = PageBytes::measure(&page)?;
            }
            self.fit_session_config_to_page_budget(&mut page, &size)?;
            self.compose_goal(&mut page);
            self.compose_usage(&mut page);
            self.compose_lost_children(&mut page)?;
            self.fit_goal_to_page_budget(&mut page, &size)?;
            self.compose_session_surface(&mut page)?;
            Ok(page)
        })
    }

    pub fn intent_snapshot(
        &self,
        project_id: SageProjectId,
        project_generation: ProjectGeneration,
        chat_id: SageChatId,
    ) -> Result<IntentSnapshot, StoreError> {
        load_intent_snapshot(&self.database, project_id, project_generation, chat_id)
    }

    pub fn acknowledge_projection_bootstrap(&self) {
        if let Some(notifier) = &self.notifier {
            let _ = notifier.acknowledge_authoritative_bootstrap();
        }
    }
}

#[cfg(test)]
mod tests;
