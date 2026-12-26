mod admission;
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

pub fn host_initialized_frame() -> Vec<u8> {
    request::initialized_notification()
}

const CODEX_BROWSE_TOOL_NAME: &str = "sage_browse";

pub use admission::{
    AdmittedCodexBinding, BINDING_ID as CODEX_BINDING_ID, CodexAdmissionUnavailable,
    CodexBindingRegistration, EntrypointIdentity, admit_discovered_codex_with_config_dir,
    startup_codex_binding_registration,
};
pub(crate) use child_transcript::normalize_child_user_message;
pub use discovery::{
    AdmittedDiscovery, CodexAccountSnapshot, CodexDiscoveryContent, CodexDiscoveryDeadline,
    CodexDiscoveryModel, CodexDiscoveryRunError, CodexModelCatalog, discover_admitted,
};
pub use host_presence::{CodexHostPresence, observe_codex_host_presence};
pub use incoming::{
    DenyResponse, FailureReason, IncomingEvent, IngressDisposition, IngressError, ModelDescriptor,
    RateLimitBucket, RateLimits, ReasoningEffort, normalize_transcript_item,
};
pub use manifest::{PINNED_SCHEMA_SHA256 as CODEX_SCHEMA_SHA256, Platform};
pub use request::{NativeProjectRoot, OutgoingRequest, RequestError, RequestKind};
pub use runtime::{
    CodexRuntime, CodexRuntimeFactory, authority::CodexProjectRootAuthority, launch_effort_option,
};
pub use state::{AdapterError, CodexAdapter, ExternalKind, ScopedExternalId};

#[cfg(any(test, feature = "test-support"))]
pub mod test_identity;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod elicitation_tests;

#[cfg(test)]
mod hard_failure_tests;

#[cfg(test)]
mod user_input_tests;
