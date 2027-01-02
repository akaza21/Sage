use std::fmt;

use sage_acp_protocol::contract::{ProjectGeneration, SageChatId, SageProjectId};

pub const OUTPUT_BYTES: usize = 1_048_576;
pub const OUTPUT_LINES: usize = 65_536;
/// Maximum bytes written in a single host PTY write call.
pub const INPUT_BYTES: usize = 4_096;
/// Maximum bytes accepted in one batched remote terminal input frame (64 KiB),
/// split on UTF-8 boundaries into `<= INPUT_BYTES` host PTY writes.
pub const MAX_REMOTE_WRITE_BATCH_BYTES: usize = 65_536;
pub const OUTPUT_CHUNK_BYTES: usize = 8_192;
pub const OUTPUT_PAGE_BYTES: usize = 48_000;
pub const MAX_COLUMNS: u16 = 500;
pub const MAX_ROWS: u16 = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TerminalDimensions {
    pub columns: u16,
    pub rows: u16,
}

impl TerminalDimensions {
    pub fn new(columns: u16, rows: u16) -> Result<Self, TerminalError> {
        validate_dimensions(columns, rows)?;
        Ok(Self { columns, rows })
    }
}

/// Returns the largest slice prefix length `<= max_len` that does not split a
/// multi-byte UTF-8 sequence. Falls back to `max_len` for non-UTF-8 byte runs.
pub fn utf8_chunk_end(bytes: &[u8], max_len: usize) -> usize {
    if bytes.len() <= max_len || max_len == 0 {
        return bytes.len().min(max_len);
    }
    let mut end = max_len;
    let floor = max_len.saturating_sub(3);
    while end > floor && (bytes[end] & 0b1100_0000) == 0b1000_0000 {
        end -= 1;
    }
    if end == 0 {
        return max_len;
    }
    if (bytes[end] & 0b1100_0000) == 0b1000_0000 {
        return max_len;
    }
    end
}

pub struct InputChunks<'a> {
    remaining: &'a [u8],
    max_chunk: usize,
}

impl<'a> Iterator for InputChunks<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining.is_empty() || self.max_chunk == 0 {
            return None;
        }
        let end = utf8_chunk_end(self.remaining, self.max_chunk).max(1);
        let (head, tail) = self.remaining.split_at(end);
        self.remaining = tail;
        Some(head)
    }
}

pub fn split_input_chunks(bytes: &[u8], max_chunk: usize) -> InputChunks<'_> {
    InputChunks {
        remaining: bytes,
        max_chunk,
    }
}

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
    #[error("Sage can't start the shell in the SHELL variable: {0}")]
    Shell(ShellFault),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ShellFault {
    #[error("it is not a full path. Set SHELL to one, such as /bin/bash, then restart Sage.")]
    NotAFullPath,
    #[error("the file does not exist. Set SHELL to another shell, then restart Sage.")]
    Missing,
    #[error("the file is not a program. Set SHELL to another shell, then restart Sage.")]
    NotAProgram,
    #[error(
        "it is not listed in /etc/shells. Add it there, or set SHELL to a listed shell and restart Sage."
    )]
    NotListed,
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
            Self::Shell(_) => "shell",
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
