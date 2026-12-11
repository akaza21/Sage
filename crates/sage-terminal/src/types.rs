use std::{fmt, time::Duration};

use sage_acp_protocol::contract::{ProjectGeneration, SageChatId, SageProjectId};
use serde::Serialize;

pub const MAX_PER_CHAT: usize = 4;
pub const MAX_PER_PROJECT: usize = 16;
pub const MAX_GLOBAL: usize = 16;
pub const OUTPUT_BYTES: usize = 1_048_576;
pub const OUTPUT_LINES: usize = 4_096;
pub const INPUT_BYTES: usize = 4_096;
pub const OUTPUT_CHUNK_BYTES: usize = 8_192;
pub const OUTPUT_PAGE_BYTES: usize = 48_000;
pub const MAX_COLUMNS: u16 = 500;
pub const MAX_ROWS: u16 = 300;

pub const TERMINAL_OUTPUT_EVENT: &str = "terminal:output";
/// Bounds frame emission to at most one coalesced push every <= 16 ms.
pub const PUSH_COALESCE_WINDOW: Duration = Duration::from_millis(12);
/// Bounds queued push frames per session so slow renderers exert backpressure.
pub const MAX_PUSH_QUEUE: usize = 16;

pub(crate) fn validate_dimensions(columns: u16, rows: u16) -> Result<(), TerminalError> {
    if (1..=MAX_COLUMNS).contains(&columns) && (1..=MAX_ROWS).contains(&rows) {
        Ok(())
    } else {
        Err(TerminalError::InvalidDimensions)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TerminalSessionId(uuid::Uuid);

impl TerminalSessionId {
    pub(crate) fn new() -> Self {
        Self(uuid::Uuid::new_v4())
    }

    pub(crate) fn from_uuid(id: uuid::Uuid) -> Self {
        Self(id)
    }

    pub fn as_uuid(self) -> uuid::Uuid {
        self.0
    }
}

impl fmt::Display for TerminalSessionId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalRevision(u64);

impl TerminalRevision {
    pub fn new(value: u64) -> Self {
        Self(value)
    }

    pub fn as_u64(self) -> u64 {
        self.0
    }
}

impl fmt::Display for TerminalRevision {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(formatter)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalHandle {
    pub id: TerminalSessionId,
    pub revision: TerminalRevision,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedTerminal {
    pub handle: TerminalHandle,
    pub shell_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TerminalError {
    #[error("terminal capacity limit reached")]
    Capacity,
    #[error("terminal scope is invalid or stale")]
    InvalidScope,
    #[error("terminal dimensions are out of bounds")]
    InvalidDimensions,
    #[error("terminal input or cursor is invalid")]
    InvalidInput,
    #[error("terminal session not found")]
    UnknownSession,
    #[error("terminal session has ended")]
    Ended,
    #[error("terminal session is busy")]
    Busy,
    #[error("terminal backend error")]
    Backend,
}

impl TerminalError {
    pub fn code(self) -> &'static str {
        match self {
            Self::Capacity => "capacity",
            Self::InvalidScope => "invalid_scope",
            Self::InvalidDimensions => "invalid_dimensions",
            Self::InvalidInput => "invalid_input",
            Self::UnknownSession => "unknown_session",
            Self::Ended => "ended",
            Self::Busy => "busy",
            Self::Backend => "backend",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalScope {
    pub project: SageProjectId,
    pub generation: ProjectGeneration,
    pub chat: Option<SageChatId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerminalOutputPage {
    pub bytes: Vec<u8>,
    pub next_cursor: u64,
    pub truncations: u64,
    pub truncated: bool,
    pub exited: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalOutputPushEvent {
    pub session_id: String,
    pub revision: String,
    pub cursor: String,
    pub next_cursor: String,
    pub bytes_base64: String,
    pub truncated: bool,
}

/// Narrow event sink implemented by the host shell to receive coalesced
/// terminal output frames.
pub trait TerminalEventSink: Send + Sync + 'static {
    fn emit_output(&self, event: TerminalOutputPushEvent);
}
