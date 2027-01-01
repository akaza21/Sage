use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use crate::service::registry::{AdmittedBindingRecord, BindingRegistry, RegistryUnavailable};
use sage_acp_protocol::{
    contract::{SageChatId, SageProjectId},
    intent::{BindingId, PageCursor},
};
use sage_acp_runtime::{
    BoundedThread, JournalHandle, ProjectionNotifier, ProjectionPublisher, SessionCoordinator,
    ThreadWaitError,
};
use sage_acp_store::{AcpChatPage, StoreError};
use sage_db::database::Database;

use sage_acp_core::SessionControlError;
#[cfg(any(test, feature = "test-support"))]
use sage_binding_codex::CodexBindingRegistration;

pub(crate) mod background_terminals;
mod bootstrap;
pub(crate) mod browser_attached;
mod browser_attachment;
mod browser_mcp;
pub(crate) mod browser_permission;
mod browser_shutdown;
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
pub(crate) use live_lanes::ChatRuntimeRelease;
pub use live_lanes::{AcpResourceStats, LIVE_RUNTIME_LANES, explicit_close_deadline};
mod permission;
mod session;
pub use chat_fork::ChatForkError;
pub use native_read::NativeReadError;
pub use permission::{PermissionDecisionIntent, PermissionDecisionResponse};
pub(crate) mod catalog_capabilities;
mod chat_fork;
pub mod checkpoint_rewind;
mod child_transcript;
mod cut_off_turn;
#[cfg(test)]
mod cut_off_turn_tests;
pub(crate) mod file_rewind;
mod goal;
mod harness_access;
pub(crate) use harness_access::HarnessTurnAccess;
pub mod import_parsers;
mod native_import;
mod native_read;
pub(crate) mod probe_gate;
mod project_switch;
pub use child_transcript::{ChildTranscriptRead, ChildTranscriptReadError};
pub use native_import::{ImportLister, ImportedHistory, ListedSessions};
pub(crate) mod registry;
#[cfg(any(debug_assertions, feature = "diagnostics"))]
pub(crate) mod runtime_identity;
mod runtime_slot;
mod session_config;
pub use session_config::QueueError;
mod session_control;
mod session_surface;
mod turn_undo;

mod session_error;
mod slash_commands;
pub(crate) mod usage;
pub(crate) mod usage_probe;
pub use session_error::{CodexSessionError, SessionDispatchError};
mod host;
pub(crate) mod project_roots;
mod shutdown;
pub use shutdown::AcpShutdownReport;
pub(crate) mod standard_auth;
#[cfg(any(test, feature = "test-support"))]
mod test_hooks;
pub use browser_mcp::session_state as browser_mcp_session_state;
pub use host::{AcpHost, AcpHostError, HostFuture, McpListenerGuard};
#[cfg(any(test, feature = "test-support"))]
pub use test_hooks::PreparedActivationProbe;

pub use codex_auth::{CodexAuthAction, CodexAuthManager, PreparedCodexAuth};
mod codex_boundary;
pub use codex_boundary::{
    CodexAdmissionRefusal, CodexApiKey, CodexAuthWindow, CodexDiscoveryWindow, CodexRunError,
    CustomExecutableRefusal,
};
pub use codex_discovery::{CodexDiscoveryManager, PreparedCodexDiscovery};
pub use codex_launch_failure::CodexLaunchSetupError;
use configuration::ServiceConfiguration;
pub use configuration::ServiceHostConfig;
use intent_snapshot::load_intent_snapshot;

use page_bytes::PageBytes;
#[cfg(any(debug_assertions, feature = "diagnostics"))]
use runtime_identity::CodexRuntimeIdentityLedger;
use runtime_slot::RuntimeSlot;

pub struct AcpService {
    pub file_stage_reader: Arc<tokio::sync::Mutex<()>>,
    database: Database,
    journal: JournalHandle,
    journal_thread: Mutex<Option<BoundedThread>>,
    session_starts: SessionCoordinator,
    lanes: Box<[live_lanes::LiveLane]>,
    idle_release: live_lanes::IdleRelease,
    publisher: Arc<dyn ProjectionPublisher>,
    notifier: Option<Arc<ProjectionNotifier>>,
    browser_permissions: Mutex<
        std::collections::HashMap<
            sage_acp_protocol::contract::SageServerRequestId,
            browser_permission::PendingBrowserPermission,
        >,
    >,
    browser_attachments: sage_browser::BrowserAttachments,
    host: Option<Arc<dyn AcpHost>>,
    agents_mcp: AtomicBool,
    delegation: crate::delegation::supervisor_handle::DelegationHandle,
    artifacts_mcp: AtomicBool,
    artifacts_notice_sink: Arc<Mutex<Option<crate::artifacts_mcp::ArtifactsNoticeSink>>>,
    browser_enabled: AtomicBool,
    registry: Arc<BindingRegistry>,
    title_admission: Arc<sage_acp_core::TitleAdmission>,
    title_settings: Option<sage_acp_core::TitleSettings>,
    codex_gate: Arc<codex_operation::CodexOperationGate>,
    codex_discovery: Arc<CodexDiscoveryManager>,
    codex_auth: Arc<CodexAuthManager>,
    codex_shared_hosts: Arc<codex_live::CodexSharedHostPool>,
    live_trees: Arc<sage_acp_core::TreeCapacityPool>,
    quota_changed: usage::QuotaChangedSlot,
    quota_probes: Arc<probe_gate::ProbeCoordinator<sage_acp_protocol::usage::UsageProbeOutcome>>,
    terminal_port: Mutex<Option<Arc<sage_terminal::TerminalSessionPort>>>,
    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    codex_runtime_identity: Arc<CodexRuntimeIdentityLedger>,
    #[cfg(test)]
    codex_runtime_release_fail_once: AtomicBool,
    #[cfg(test)]
    codex_runtime_release_fail_always: AtomicBool,
    #[cfg(test)]
    runtime_port_finish_park_failure: Mutex<bool>,
}

impl AcpService {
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

    pub fn codex_discovery_manager(&self) -> Arc<CodexDiscoveryManager> {
        Arc::clone(&self.codex_discovery)
    }

    pub fn resolve_session_binding(
        &self,
        requested: &BindingId,
    ) -> Result<AdmittedBindingRecord<'_>, RegistryUnavailable> {
        self.registry
            .resolve(requested.as_str())
            .inspect_err(|error| {
                if matches!(
                    error,
                    RegistryUnavailable::Admission(CodexAdmissionRefusal::Drift)
                ) {
                    self.codex_discovery.invalidate();
                    self.codex_auth.invalidate();
                }
            })
    }

    pub fn dispatch_session_turn(
        &self,
        binding_id: &BindingId,
        intent: sage_acp_runtime::HostPromptIntent,
    ) -> Result<sage_acp_runtime::HostOutcome, sage_acp_core::PromptSendError<SessionDispatchError>>
    {
        self.with_user_turn_subagent_updates(intent, |intent| {
            let intent = self.recycle_for_access_mode_if_needed(binding_id, intent)?;
            self.resolve_session_binding(binding_id)
                .map_err(|_| {
                    sage_acp_core::PromptSendError::not_started(SessionDispatchError::Binding)
                })?
                .dispatch_turn(self, intent)
                .map_err(|failure| failure.map(SessionDispatchError::Operation))
        })
    }

    pub fn dispatch_session_cancel(
        &self,
        binding_id: &BindingId,
        intent: sage_acp_runtime::HostCancelIntent,
    ) -> Result<sage_acp_runtime::HostOutcome, SessionDispatchError> {
        self.registry
            .route(binding_id.as_str())
            .map_err(|_| SessionDispatchError::Binding)?
            .dispatch_cancel(self, intent)
            .map_err(SessionDispatchError::Operation)
    }

    pub fn load_chat_page(
        &self,
        project_id: SageProjectId,
        chat_id: SageChatId,
        cursor: Option<PageCursor>,
    ) -> Result<AcpChatPage, StoreError> {
        self.load_chat_page_measured(project_id, chat_id, cursor)
            .map(|measured| measured.page)
    }

    pub fn load_chat_page_measured(
        &self,
        project_id: SageProjectId,
        chat_id: SageChatId,
        cursor: Option<PageCursor>,
    ) -> Result<sage_acp_store::MeasuredChatPage, StoreError> {
        sage_core::blocking::in_place(|| {
            let measured = sage_acp_store::load_chat_page_measured(
                &self.database,
                project_id.clone(),
                chat_id.clone(),
                cursor.clone(),
                0,
            )?;
            self.compose_loaded_page(measured, project_id, chat_id, cursor, None)
        })
    }

    pub fn refresh_chat_page_measured(
        &self,
        project_id: SageProjectId,
        chat_id: SageChatId,
        prev: &AcpChatPage,
        prev_sizes: &sage_acp_store::PageSizeCache,
    ) -> Result<sage_acp_store::MeasuredChatPage, StoreError> {
        sage_core::blocking::in_place(|| {
            let measured = sage_acp_store::refresh_chat_page_measured(
                &self.database,
                project_id.clone(),
                chat_id.clone(),
                prev,
                prev_sizes,
                0,
            )?;
            self.compose_loaded_page(
                measured,
                project_id,
                chat_id,
                None,
                Some((prev, prev_sizes)),
            )
        })
    }

    fn compose_loaded_page(
        &self,
        mut measured: sage_acp_store::MeasuredChatPage,
        project_id: SageProjectId,
        chat_id: SageChatId,
        cursor: Option<PageCursor>,
        prev: Option<(&AcpChatPage, &sage_acp_store::PageSizeCache)>,
    ) -> Result<sage_acp_store::MeasuredChatPage, StoreError> {
        self.compose_session_config(&mut measured.page)?;
        if self.compose_lost_children(&mut measured.page)? {
            measured.remeasure_turns()?;
        }
        let mut size = PageBytes::from_measured(measured.sizes.turns_bytes);
        if let Some(reserve) = session_config::config_reserve(&mut measured.page, &size)? {
            measured = match prev {
                Some((prev_page, prev_sizes)) if cursor.is_none() => {
                    sage_acp_store::refresh_chat_page_measured(
                        &self.database,
                        project_id,
                        chat_id,
                        prev_page,
                        prev_sizes,
                        reserve,
                    )?
                }
                _ => sage_acp_store::load_chat_page_measured(
                    &self.database,
                    project_id,
                    chat_id,
                    cursor,
                    reserve,
                )?,
            };
            self.compose_session_config(&mut measured.page)?;
            if self.compose_lost_children(&mut measured.page)? {
                measured.remeasure_turns()?;
            }
            size = PageBytes::from_measured(measured.sizes.turns_bytes);
        }
        self.fit_session_config_to_page_budget(&mut measured.page, &size)?;
        self.compose_goal(&mut measured.page);
        self.compose_usage(&mut measured.page);
        self.fit_goal_to_page_budget(&mut measured.page, &size)?;
        self.compose_session_surface(&mut measured, &size)?;
        Ok(measured)
    }

    pub fn acknowledge_projection_bootstrap(&self) {
        if let Some(notifier) = &self.notifier {
            let _ = notifier.acknowledge_authoritative_bootstrap();
        }
    }
}
