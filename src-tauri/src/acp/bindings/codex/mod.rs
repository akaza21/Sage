//! This module deliberately has no launcher. A validated candidate remains
//! unavailable until a separately admitted native artifact is supplied.

mod admission;
mod auth;
mod child_transcript;
mod degrade;
mod discovery;
mod host_presence;
mod incoming;
#[cfg(feature = "codex-provisioning-helper")]
mod managed;
mod manifest;
pub(crate) use manifest::known_commands;
#[cfg(feature = "codex-provisioning-helper")]
mod physical;
#[cfg(feature = "codex-provisioning-helper")]
mod provisioning;
mod request;
pub(crate) mod runtime;
mod shared_scope;
pub(crate) use shared_scope::CodexScope;
mod state;
mod turn_policy;

pub(crate) fn host_initialize_frame(id: u64) -> Result<Vec<u8>, ()> {
    request::OutgoingRequest::initialize(id)
        .map(|request| request.bytes)
        .map_err(|_| ())
}

pub(crate) fn host_initialized_frame() -> Result<Vec<u8>, ()> {
    request::OutgoingRequest::initialized_notification().map_err(|_| ())
}

// Codex Responses dynamic function names cannot contain dots. This alias is
// confined to the Codex adapter; shared consumers use the ACP extension method
// `_sage/browse`.
const CODEX_BROWSE_TOOL_NAME: &str = "sage_browse";

#[cfg(test)]
pub(crate) use admission::BINDING_DIGEST_HEX as CODEX_BINDING_DIGEST_HEX;
pub(crate) use admission::BINDING_ID as CODEX_BINDING_ID;
pub(crate) use admission::{
    AdmittedCodexBinding, CodexAdmissionUnavailable, CodexBindingRegistration,
    admit_discovered_codex_with_config_dir, startup_codex_binding_registration,
};
pub(crate) use auth::{
    AuthBrowser, AuthTransport, CodexAuthDeadline, CodexAuthError, CodexAuthMode,
    CodexAuthNotification, CodexAuthOutcome, CodexAuthProtocol, NativeApiKey, NativeAuthUrl,
    NativeBrowser, NativeLoginId, ProductionAuthTransport, run_account_protocol,
    run_api_key_protocol, run_login_protocol, run_logout_protocol,
};
pub(crate) use child_transcript::{
    NativeSessionsPage, NativeTurnsPage, normalize_child_user_message,
};
pub(crate) use degrade::is_desktop_fixture_protocol;
pub(crate) use discovery::{
    AdmittedDiscovery, CodexAccountSnapshot, CodexDiscoveryContent, CodexDiscoveryDeadline,
    CodexDiscoveryRunError, CodexModelCatalog, CodexModelSnapshot, CodexProcessTransport,
    DiscoveryZeroProcess, ProcessLaunchPolicy, discover_admitted,
};
#[cfg(test)]
pub(crate) use discovery::{
    CodexDiscoveryProtocol, DiscoveryTransport, RevalidationCheckpoint, run_discovery_protocol,
};
pub(crate) use host_presence::{CodexHostPresence, observe_codex_host_presence};
pub(crate) use incoming::ResourceMapper;
pub(crate) use incoming::normalize_transcript_item;
#[cfg(test)]
pub(crate) use incoming::{IncomingEvent, IngressDisposition};
pub(crate) use manifest::PINNED_SCHEMA_SHA256 as CODEX_SCHEMA_SHA256;
#[cfg(test)]
pub(crate) use manifest::Platform;
#[cfg(all(windows, feature = "codex-provisioning-helper"))]
pub(crate) use provisioning::{
    HelperOperation, execute_boundary_publication, execute_boundary_recover,
    execute_boundary_remove, execute_boundary_update, helper_operation,
};
pub(crate) use runtime::{
    CodexRuntime, CodexRuntimeFactory, authority::CodexProjectRootAuthority, launch_effort_option,
};
#[cfg(test)]
pub(crate) use state::CodexAdapter;

#[cfg(test)]
pub(crate) mod test_identity;

#[cfg(test)]
pub(crate) mod test_transcript;

#[cfg(test)]
mod tests;

#[cfg(test)]
mod elicitation_tests;

#[cfg(test)]
mod hard_failure_tests;

#[cfg(test)]
mod user_input_tests;
