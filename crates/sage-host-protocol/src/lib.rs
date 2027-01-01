//! Pure wire contracts, framing, and host-domain types for Sage remote hosts.
//!
//! Invariant: zero I/O, zero SQLite, zero Tokio, and zero GPUI dependencies.

pub(crate) mod b64_bytes;
pub mod codec;
mod codec_json;
pub mod event;
mod event_stream;
pub mod frame;
pub mod id;
pub mod json_patch;
pub mod route;
pub mod rpc;
mod rpc_artifacts;
mod rpc_editor;
mod rpc_fs_git;
mod rpc_git_term;
mod rpc_ops;
mod rpc_project;
mod rpc_repository;
mod rpc_response;
mod rpc_session;
mod rpc_threads;
mod rpc_types;
pub mod wire_turbo;
mod wire_turbo_deflate;
