pub(crate) mod artifacts;
pub(crate) mod attached_context;
pub(crate) mod attached_context_artifact;
pub(crate) mod attached_context_render;
pub(crate) mod background_output;
pub(crate) mod background_terminals;
pub(crate) mod bindings;
#[cfg_attr(
    not(windows),
    expect(dead_code, reason = "the in-app browser runtime is WebView2-only")
)]
pub mod browser;
#[cfg(feature = "acp-fixture")]
mod characterization_observation;
pub(crate) use bindings::adapter::slash_commands::placement as command_placement;
pub(crate) mod delegation;
pub(crate) mod elicitation_form;
pub(crate) mod errors;
#[cfg(any(test, feature = "acp-fixture"))]
pub mod fixture;
pub(crate) mod goal;
pub(crate) mod ipc;
pub(crate) mod mcp;
pub(crate) mod migration;
pub(crate) mod package_manifest;
pub(crate) mod process;
pub mod projection;
pub(crate) mod prompt_files;
pub(crate) mod prompt_mentions;
pub(crate) mod prompt_send;
pub(crate) mod recovery;
pub(crate) mod redaction;
pub(crate) mod resource_mapper;
pub(crate) mod runtime;
pub(crate) mod semantic_ingress;
pub(crate) mod service;
pub(crate) mod session_action;
pub(crate) mod session_config;
pub(crate) use bindings::adapter::slash_commands;
pub(crate) mod store;
pub(crate) mod transcript_quote;
pub(crate) mod transport;
pub(crate) mod turn_undo;

#[cfg(test)]
mod tests {
    mod contract;
    mod render_parity;
}
