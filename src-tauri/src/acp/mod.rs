pub(crate) mod artifacts;
pub(crate) mod attached_context;
pub(crate) mod attached_context_artifact;
pub(crate) mod attached_context_render;
pub(crate) mod bindings;
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "the in-app browser runtime is WebView2-only")
)]
pub mod browser;
pub(crate) use core::command_list::placement as command_placement;
pub(crate) use sage_acp_core as core;
pub use sage_acp_store::projection;
#[cfg(test)]
pub(crate) use sage_acp_store::recovery;
pub(crate) use sage_acp_store::{migration, session_config, store};
pub(crate) mod delegation;
#[cfg(any(test, feature = "acp-fixture"))]
pub mod fixture;
pub(crate) mod ipc;
pub(crate) mod package_manifest;
pub(crate) mod prompt_files;
pub(crate) mod prompt_mentions;
pub(crate) mod prompt_send;
pub(crate) mod runtime;
pub(crate) mod semantic_ingress;
pub(crate) mod service;
#[cfg(all(test, feature = "acp-fixture"))]
pub(crate) mod store_fixtures;
pub(crate) use core::command_list as slash_commands;
pub(crate) mod transcript_quote;
pub(crate) mod turn_undo;
#[cfg(test)]
pub(crate) mod wire_contract;
#[cfg(test)]
pub(crate) mod wire_replay;
pub(crate) use crate::acp::core::{
    background_output, background_terminals, elicitation_form, errors, goal, mcp, process,
    redaction, resource_mapper, session_action, transport,
};

#[cfg(test)]
mod tests {
    mod access_policy;
    mod command_marker;
    mod contract;
    mod mcp_wire;
    mod migration_runtime;
    mod permission_requests;
    mod render_parity;
    mod session_action;
    pub(crate) mod store;
    mod transport_decode;
}
