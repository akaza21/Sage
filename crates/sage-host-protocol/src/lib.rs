//! Pure wire contracts, framing, and host-domain types for Sage remote hosts.
//!
//! Invariant: zero I/O, zero SQLite, zero Tokio, and zero GPUI dependencies.

pub mod codec;
mod codec_json;
pub mod event;
pub mod frame;
pub mod id;
pub mod route;
pub mod rpc;
mod rpc_fs_git;
mod rpc_ops;
