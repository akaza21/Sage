pub mod attached_context;
pub(crate) mod attached_context_artifact;
pub(crate) mod attached_context_render;
pub(crate) mod bindings;
pub mod chat_queue;
pub mod delegation;
pub(crate) mod error;
#[cfg(feature = "fixture")]
pub(crate) mod fixture;
pub mod ipc;
pub mod prompt_mentions;
pub mod service;
#[cfg(all(test, feature = "fixture"))]
pub(crate) use sage_acp_store::store_fixtures;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod transcript_quote;
pub(crate) mod turn_undo;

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
