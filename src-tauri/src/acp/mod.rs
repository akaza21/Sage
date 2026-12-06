pub(crate) mod artifacts;
pub(crate) mod bindings;
pub mod browser;
#[cfg(windows)]
mod browser_operation;
pub(crate) use core::command_list::placement as command_placement;
pub(crate) use sage_acp_core as core;
#[cfg(all(test, feature = "acp-fixture"))]
pub(crate) use sage_acp_core::transport;
pub use sage_acp_store::projection;
#[cfg(test)]
pub(crate) use sage_acp_store::session_config;
pub(crate) use sage_acp_store::{migration, store};
pub(crate) mod delegation;
pub(crate) mod host;
pub(crate) mod prompt_file_commands;
mod renderer_recreation;
pub(crate) use renderer_recreation::RendererRecreationReloadLifecycle;
pub(crate) mod runtime;
pub(crate) mod service;
pub(crate) use crate::acp::core::{
    background_output, background_terminals, errors, goal, mcp, package_manifest, process,
    redaction, resource_mapper, session_action,
};
pub(crate) use core::command_list as slash_commands;
#[cfg(test)]
pub(crate) use sage_acp_service::prompt_send;
pub(crate) use sage_acp_service::{attached_context, ipc, prompt_mentions, transcript_quote};

#[cfg(all(test, windows, feature = "acp-fixture"))]
mod characterization_external_tests;
#[cfg(test)]
mod migration_runtime_tests;
#[cfg(test)]
mod snapshot_reopen_tests;
