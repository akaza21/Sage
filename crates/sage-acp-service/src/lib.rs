pub mod artifacts_mcp;
mod attached_context;
mod attached_context_artifact;
mod attached_context_render;
mod bindings;
mod chat_queue;
mod delegation;
mod error;
mod ipc;
mod mcp_tcp;
mod prompt_mentions;
mod service;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod transcript_quote;
mod turn_undo;

pub use artifacts_mcp::{
    ARTIFACTS_MCP_BRIDGE_ARG, ARTIFACTS_MCP_SERVER_NAME, ArtifactsChangedNotice, ArtifactsMcpPort,
    ArtifactsMcpServer, ArtifactsMcpTcpHost, ArtifactsNoticeSink, ArtifactsPortError,
    CreateArtifactArgs, CreateArtifactResult, PatchArtifactArgs, ReadArtifactArgs,
    StoreArtifactsPort, UpdateArtifactArgs, UpdateArtifactResult, artifacts_mcp_tools,
    run_artifacts_mcp_bridge_if_requested, validate_artifact_payload,
};
pub use attached_context::{
    AttachedContext, AttachedContextError, AttachedContexts, BrowserElementRefusal,
    BrowserPageContext, BrowserPageKind, DiffLineCommentContext, DiffLineCommentKind, DiffLineSide,
    admit_browser_elements, effective_prompt,
};
pub use attached_context_artifact::{ArtifactAnnotationContext, ArtifactAnnotationKind};
pub use chat_queue::{
    ChatQueueStore, DurableQueuedPrompt, MAX_DURABLE_QUEUED_PROMPTS, QueuedPromptStatus,
};
pub use delegation::mcp::{AgentsMcpServer, AgentsOrchestrationPort, SERVER_INSTRUCTIONS};
pub use delegation::mcp_transport::{
    AgentsMcpStopHandle, AgentsMcpTcpHost, run_agents_mcp_bridge_if_requested,
};
pub use delegation::observer::DelegationObserver;
pub use delegation::port::ServiceAgentsPort;
pub use delegation::runner::{
    AdmittedHarness, AdmittedModel, ChildOwnerRef, ChildRunner, ChildSteerRequest,
    ChildTurnRequest, DelegationNotice, DelegationNoticeSink, DispatchMode, DispatchReceipt,
    RunnerError,
};
pub use delegation::schema::agents_mcp_tools;
pub use delegation::supervisor::DelegationSupervisor;
pub use delegation::supervisor_handle::DelegationHandle;
pub use delegation::supervisor_wait::WaitCancelToken;
pub use delegation::wake::{
    DeliveryOutcome, WAKE_BATCH_WINDOW, WakeNoticeItem, build_notice_items,
    commit_pending_subagent_updates, execute_parent_delivery, format_attached_updates,
    format_wake_notice, prepare_pending_subagent_updates,
};
pub use delegation::watchdog::{
    MODEL_TIMEOUT_SECS, PROGRESS_FLUSH_INTERVAL_SECS, STALL_NOTICE_SECS, TOOL_TIMEOUT_SECS,
    WatchdogAction, WatchdogActionKind, WatchdogTracker,
};
pub use delegation::wire::{
    AGENTS_PROTOCOL_VERSION, CallerInfo, CancelArgs, CancelResult, CapabilitiesResult,
    DelegationError, DelegationErrorCode, DelegationLimitsView, DeliveryReceipt,
    HarnessCapabilityEntry, HarnessModelEntry, HarnessRuntimeCapabilities, ListSubthreadsArgs,
    ListSubthreadsResult, MessageArgs, MessageResult, ReadArgs, ReadReceiptView, ReadResult,
    SPAWN_NEXT_GUIDANCE, SpawnArgs, SpawnResult, SubthreadDeliveryView, SubthreadIdentityView,
    SubthreadView, WaitArgs, WaitResult, allowed_child_access_modes, summary_to_view,
};
pub use delegation::{
    AGENTS_MCP_BRIDGE_ARG, access_mode_wire, clamp_access_mode, parse_access_mode,
};
pub use error::{BrowserAttachmentError, BrowserTabQueryError, PickedImageError, PromptDraftError};
pub use ipc::{
    AcpCapacityResource, AcpConflictResource, AcpIpcError, AcpUnavailableReason,
    ActivateAcpSessionRequest, CancelAcpTurnRequest, CloseAcpSessionRequest, CodexAuthPhase,
    CodexAuthResponse, CodexAuthScope, CodexDiscoveryAccount, CodexDiscoveryResponse,
    GetAcpChatPageRequest, GetCodexDiscoveryRequest, SendAcpTurnFailure, SendAcpTurnRequest,
    StagedSelection, StartAcpSessionRequest, SteerAcpTurnRequest, validate_cancel_intent,
    validate_session_intent, validate_steer_intent,
};
pub use prompt_mentions::{MentionRoot, mention_tokens, resolve as resolve_mentions};
pub use sage_binding_acp::configure_antigravity_models_cache_path;
#[cfg(any(test, feature = "test-support"))]
pub use service::PreparedActivationProbe;
pub use service::background_terminals::{
    TerminalsError, absent_runtime as absent_terminal_runtime,
};
pub use service::browser_attached::{
    AttachedSessionCapability, AttachedTabFactory, BrowserSessionContext,
    with_pause as with_browser_pause, with_session_owner_guards,
};
#[cfg(windows)]
pub use service::browser_mcp_session_state;
pub use service::browser_permission::{
    BrowserPermissionDecisionResponse, BrowserPermissionOwner, ServiceBrowserPermissionDecider,
    is_browser_request_kind,
};
pub use service::file_rewind::FileRewindPreview;
pub use service::handoff_context::attach_harness_switch_context;
pub use service::project_roots::ProjectRoots;
pub use service::prompt_files::draft::DraftOwner;
pub use service::prompt_files::limits::{DISPATCH_OVER, IMAGE_OVER_COUNT};
pub use service::prompt_files::picked_images::{
    DraftImage, PickedImage, PreparedImage, for_draft as draft_picked_images,
    prepare as prepare_picked_images, prepare_image, store as store_picked_images, store_image,
    unstore as unstore_picked_images,
};
pub use service::prompt_files::read::{Picked, read_picked};
pub use service::prompt_files::{
    FileStages, FileSummary, PASTED_TEXT_NAME, RetryOrigin, Selection, StagedFiles, attachment,
    release_detached, retry_origin,
};
pub use service::registry::access::{
    admitted_access_modes_for_binding, governs_session_modes, lists_mode, offers_mode,
    resolve_turn_mode_for_binding, session_mode_for_binding, starting_access_modes,
    turn_mode_for_binding,
};
pub use service::registry::{
    AdmittedBindingRecord, AuthProvider, BindingIdentity, BindingProjectRoot,
    BindingProjectRootError, BindingRecord, BindingRegistry, BoundBuild, CodexRootAuthorityStore,
    LaunchEffortChoice, ModelProvider, RegistryUnavailable, StandardAcpProjectRoots,
    canonical_access_binding_key, check_custom_acp_executable, known_commands,
    observe_codex_host_present, pi_bridge_checkout_root, prepare_prompt_images,
    prompt_image_bounds, requires_prompt_image_echo_fit, transcode_clipboard_bmp_to_png,
    use_pi_bridge_profile_copy,
};
#[cfg(all(any(test, feature = "test-support"), windows))]
pub use service::registry::{
    TEST_BINDING_ID, take_test_cancel_dispatch_for_test, take_test_close_dispatch_for_test,
    take_test_factory_construction_for_test, take_test_turn_dispatch_for_test,
};
#[cfg(any(test, feature = "test-support"))]
pub use service::standard_auth::terminal_args_for_test as standard_auth_terminal_args_for_test;
pub use service::standard_auth::{
    StandardAcpAuthFailure, StandardAcpAuthOutcome, TerminalSignInLaunch,
    execute_authenticate as execute_standard_auth,
};
pub use service::usage::{
    HarnessQuotaDto, ProviderSpendDto, ProviderUsageSummaryDto, QuotaWindowDto, SpendTotalsDto,
};
pub use service::usage_probe::{QuotaProbeTrigger, should_probe_harness_quota};
pub use service::{
    AcpHost, AcpHostError, AcpService, ChatForkError, ChildTranscriptRead,
    ChildTranscriptReadError, CodexAdmissionRefusal, CodexApiKey, CodexAuthAction,
    CodexAuthManager, CodexAuthWindow, CodexDiscoveryManager, CodexDiscoveryWindow,
    CodexLaunchSetupError, CodexRunError, CodexSessionError, CustomExecutableRefusal, HostFuture,
    ImportLister, ImportedHistory, LIVE_RUNTIME_LANES, ListedSessions, McpListenerGuard,
    NativeReadError, PermissionDecisionIntent, PermissionDecisionResponse, PreparedCodexAuth,
    PreparedCodexDiscovery, QueueError, ServiceHostConfig, SessionDispatchError,
    UndoneRelaunchError, explicit_close_deadline,
};
#[cfg(all(windows, feature = "fixture"))]
pub use service::{
    CHARACTERIZATION_BINDING_DIGEST, CHARACTERIZATION_BINDING_ID, CharacterizationArtifact,
    CharacterizationBinding, CharacterizationCase, CharacterizationError,
};
pub use transcript_quote::{
    QuoteKind, QuoteSourceMismatch, TranscriptQuoteContext, validate_quote_sources,
};

#[cfg(test)]
mod tests {
    mod access_policy;
    #[cfg(windows)]
    mod codex_first_send;
    mod contract;
    mod permission_requests;
    mod render_parity;
}
