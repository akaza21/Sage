#![warn(unreachable_pub)]

pub mod attached_context;
pub mod attached_context_artifact;
pub mod attached_context_render;
pub mod bindings;
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "the in-app browser runtime is WebView2-only")
)]
pub mod browser;
pub mod chat_queue;
#[cfg(any(test, feature = "fixture"))]
pub mod fixture;
pub mod ipc;
pub mod prompt_mentions;
pub mod prompt_send;
pub mod repository_mutation_guard;
pub mod runtime;
pub mod semantic_ingress;
pub mod service;
#[cfg(all(test, feature = "fixture"))]
mod store_fixtures;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod transcript_quote;
pub mod turn_undo;
pub mod turn_workspace;

#[cfg(test)]
mod wire_contract;
#[cfg(test)]
mod wire_replay;

#[cfg(test)]
mod tests {
    mod access_policy;
    mod command_marker;
    mod contract;
    mod mcp_wire;
    mod permission_requests;
    mod render_parity;
    mod session_action;
    pub(crate) mod store;
    mod transport_decode;
}
