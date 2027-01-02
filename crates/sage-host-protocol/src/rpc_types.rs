use serde::{Deserialize, Serialize};

use crate::json_patch::JsonPatch;

pub const MAX_KEPT_READS: usize = 8;

pub use sage_core::limits::{
    LEGACY_REMOTE_STAGE_CHUNK_BYTES as LEGACY_PROMPT_ATTACHMENT_CHUNK_BYTES,
    MAX_CONCURRENT_ATTACHMENT_CHUNKS,
    REMOTE_STAGE_CHUNK_BYTES as BATCH_PROMPT_ATTACHMENT_CHUNK_BYTES,
};

pub const UNSENT_QUEUE_TIMEOUT_MESSAGE: &str = "request timed out in local queue before being sent";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(tag = "code", rename_all = "camelCase")]
pub enum HostRpcError {
    #[error("{message}")]
    InvalidRequest { message: String },
    #[error("not found: {message}")]
    NotFound { message: String },
    #[error("permission denied: {message}")]
    PermissionDenied { message: String },
    #[error("conflict: {message}")]
    Conflict { message: String },
    #[error("capacity exceeded: {message}")]
    CapacityExceeded { message: String },
    #[error("unsupported operation: {message}")]
    Unsupported { message: String },
    #[error("operation timed out: {message}")]
    Timeout { message: String },
    #[error("host is busy: {message}")]
    HostBusy { message: String },
    #[error("protocol version mismatch: client={client_version}, host={host_version}")]
    VersionMismatch {
        client_version: u32,
        host_version: u32,
    },
    #[error("host disconnected: {message}")]
    Disconnected { message: String },
}

impl HostRpcError {
    /// Timeout returned when a request expired in the local send queue before hitting the wire.
    pub fn unsent_timeout() -> Self {
        Self::Timeout {
            message: UNSENT_QUEUE_TIMEOUT_MESSAGE.to_owned(),
        }
    }

    /// Returns `true` when this timeout occurred before the request was ever sent on the wire.
    pub fn is_unsent_timeout(&self) -> bool {
        matches!(self, Self::Timeout { message } if message == UNSENT_QUEUE_TIMEOUT_MESSAGE)
    }
}

/// Typed, hashable cache key for repeatable host reads (`#1409`), avoiding JSON serialization on lookup.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RepeatedReadKey {
    Bootstrap,
    ResyncSnapshot {
        active_project_id: Option<String>,
        visible_chat_ids: Vec<String>,
    },
    LoadChatPageNewest {
        project_id: String,
        chat_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedRead {
    pub version: u64,
    pub changes: JsonPatch,
}
