mod admission;
mod auth;
mod child_transcript;
mod degrade;
mod discovery;
mod host_presence;
mod incoming;
mod manifest;
mod request;
mod runtime;
mod shared_scope;
mod state;
mod turn_policy;

pub use manifest::known_commands;
pub use shared_scope::CodexScope;

pub fn host_initialize_frame(id: u64) -> Option<Vec<u8>> {
    request::OutgoingRequest::initialize(id)
        .map(|request| request.bytes)
        .ok()
}

pub fn host_initialized_frame() -> Option<Vec<u8>> {
    request::OutgoingRequest::initialized_notification().ok()
}

const CODEX_BROWSE_TOOL_NAME: &str = "sage_browse";

#[cfg(any(test, feature = "test-support"))]
pub use admission::BINDING_DIGEST_HEX as CODEX_BINDING_DIGEST_HEX;
pub use admission::BINDING_ID as CODEX_BINDING_ID;
pub use admission::{
    AdmittedCodexBinding, CodexAdmissionUnavailable, CodexBindingRegistration, EntrypointIdentity,
    admit_discovered_codex_with_config_dir, startup_codex_binding_registration,
};
pub use auth::{
    AuthBrowser, AuthTransport, CodexAuthDeadline, CodexAuthError, CodexAuthOutcome,
    CodexAuthProtocol, CodexAuthRequest, NativeApiKey, NativeAuthUrl, NativeBrowser, NativeLoginId,
    ProductionAuthTransport, run_account_protocol, run_api_key_protocol, run_login_protocol,
    run_logout_protocol,
};
pub(crate) use auth::{CodexAuthMode, CodexAuthNotification};
#[cfg(any(test, feature = "test-support"))]
pub use child_transcript::ChildTranscriptError;
pub(crate) use child_transcript::normalize_child_user_message;
pub use degrade::{ProjectionUnavailable, is_desktop_fixture_protocol};
pub use discovery::{
    AdmittedDiscovery, CodexAccountSnapshot, CodexDiscoveryContent, CodexDiscoveryDeadline,
    CodexDiscoveryError, CodexDiscoveryModel, CodexDiscoveryRunError, CodexModelCatalog,
    CodexModelSnapshot, CodexProcessTransport, DiscoveryRequest, DiscoveryZeroProcess,
    ProcessLaunchPolicy, discover_admitted,
};
pub use discovery::{
    CodexDiscoveryProtocol, DiscoveryTransport, RevalidationCheckpoint, run_discovery_protocol,
};
pub use host_presence::{CodexHostPresence, observe_codex_host_presence};
pub use incoming::{
    DenyResponse, FailureReason, IncomingEvent, IngressDisposition, IngressError, ModelDescriptor,
    RateLimitBucket, RateLimits, ReasoningEffort, normalize_transcript_item,
};
pub use manifest::PINNED_SCHEMA_SHA256 as CODEX_SCHEMA_SHA256;
pub use manifest::Platform;
pub use request::{NativeProjectRoot, OutgoingRequest, RequestError, RequestKind};
pub use runtime::{
    CodexRuntime, CodexRuntimeFactory, authority::CodexProjectRootAuthority, launch_effort_option,
};
pub use state::{AdapterError, CodexAdapter, ExternalKind, ScopedExternalId};

#[cfg(any(test, feature = "test-support"))]
pub mod test_identity;

#[cfg(any(test, feature = "test-support"))]
pub mod test_transcript;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod elicitation_tests;

#[cfg(test)]
mod hard_failure_tests;

#[cfg(test)]
mod user_input_tests;
