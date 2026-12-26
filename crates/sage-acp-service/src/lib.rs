pub mod artifacts_mcp;
mod attached_context;
mod attached_context_artifact;
mod bindings;
mod chat_queue;
mod delegation;
mod error;
mod ipc;
mod mcp_rpc;
mod mcp_tcp;
mod prompt_mentions;
mod service;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
mod transcript_quote;

pub use artifacts_mcp::{
    ARTIFACTS_MCP_BRIDGE, ARTIFACTS_MCP_BRIDGE_ARG, ARTIFACTS_MCP_SERVER_NAME, ArtifactChange,
    ArtifactsMcpServer, ArtifactsNotice, ArtifactsNoticeSink, CreateArtifactArgs,
    PatchArtifactArgs, ReadArtifactArgs, SavedArtifact, StoreArtifactsPort, UpdateArtifactArgs,
    artifacts_mcp_tools, validate_artifact_payload,
};
pub use attached_context::{
    AttachedContext, AttachedContextError, AttachedContexts, BrowserElementRefusal,
    BrowserPageContext, BrowserPageKind, DiffLineCommentContext, DiffLineCommentKind, DiffLineSide,
    admit_browser_elements,
};
pub use attached_context_artifact::{ArtifactAnnotationContext, ArtifactAnnotationKind};
pub use chat_queue::{
    ChatQueueStore, DurableQueuedPrompt, MAX_DURABLE_QUEUED_PROMPTS, QueuedPromptStatus,
};
pub use delegation::access_rank;
pub use delegation::mcp::{AgentsMcpServer, SERVER_INSTRUCTIONS};
pub use delegation::mcp_transport::AGENTS_MCP_BRIDGE;
pub use delegation::observer::DelegationObserver;
pub use delegation::port::ServiceAgentsPort;
pub use delegation::runner::{
    AdmittedHarness, AdmittedModel, ChildOwnerRef, ChildRunner, ChildSteerRequest,
    ChildTurnRequest, DelegationNotice, DelegationNoticeSink, DispatchMode, DispatchReceipt,
    RunnerError,
};
pub use delegation::schema::agents_mcp_tools;
pub use delegation::supervisor_handle::{DelegationHandle, DelegationSupervisor};
pub use delegation::supervisor_wait::WaitCancelToken;
pub use delegation::wake::{
    DeliveryOutcome, WAKE_BATCH_WINDOW, execute_parent_delivery, format_wake_notice,
    prepare_pending_subagent_updates,
};
pub use delegation::wire::{
    AGENTS_PROTOCOL_VERSION, DelegationError, DelegationErrorCode, SubthreadDeliveryView,
    SubthreadIdentityView, SubthreadView, WaitArgs, WaitResult, summary_to_view,
};
pub use error::{BrowserAttachmentError, BrowserTabQueryError};
pub use ipc::{CodexDiscoveryAccount, CodexDiscoveryResponse, GetCodexDiscoveryRequest};
pub use mcp_tcp::{LoopbackMcpListener, McpBridge, McpStopHandle, run_mcp_bridge_if_requested};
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
pub use service::browser_mcp_session_state;
pub use service::browser_permission::{
    BrowserPermissionOwner, ServiceBrowserPermissionDecider, is_browser_request_kind,
};
pub use service::project_roots::ProjectRoots;
pub use service::registry::access::{bound_access_modes, governs_session_modes, lists_mode};
pub use service::registry::{
    AdmittedAgent, AdmittedBindingRecord, AgentBinding, BindingIdentity, BindingProjectRoot,
    BindingProjectRootError, BindingRegistry, BoundBuild, LaunchEffortChoice, RegistryUnavailable,
    canonical_access_binding_key, check_custom_acp_executable, known_commands,
    observe_codex_host_present, pi_bridge_checkout_root, prepare_prompt_images,
    prompt_image_bounds, requires_prompt_image_echo_fit, transcode_clipboard_bmp_to_png,
    use_pi_bridge_profile_copy,
};
#[cfg(any(test, feature = "test-support"))]
pub use service::standard_auth::terminal_args_for_test as standard_auth_terminal_args_for_test;
pub use service::standard_auth::{
    StandardAcpAuthFailure, StandardAcpAuthOutcome, TerminalSignInLaunch,
    execute_authenticate as execute_standard_auth,
};
pub use service::usage_probe::{QuotaProbeTrigger, should_probe_harness_quota};
pub use service::{
    AcpHost, AcpHostError, AcpService, ChatForkError, ChildTranscriptRead,
    ChildTranscriptReadError, CodexAdmissionRefusal, CodexDiscoveryManager, CodexDiscoveryWindow,
    CodexLaunchSetupError, CodexRunError, CodexSessionError, CustomExecutableRefusal, HostFuture,
    ImportLister, ImportedHistory, LIVE_RUNTIME_LANES, ListedSessions, McpListenerGuard,
    NativeReadError, PermissionDecisionIntent, PreparedCodexDiscovery, QueueError,
    ServiceHostConfig, SessionDispatchError, explicit_close_deadline,
};
pub use transcript_quote::{QuoteKind, TranscriptQuoteContext};

#[cfg(test)]
mod tests {
    mod access_policy;
    mod contract;
    mod permission_requests;
    mod render_parity;
}
