//! Bounded offline streaming session parsers for Claude Code, Codex, and Pi,
//! plus pure-Rust Git worktree-to-main-checkout path folding.

use std::path::PathBuf;

use sage_acp_protocol::{
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState},
};
use thiserror::Error;

pub const MAX_FILES_PER_HARNESS_SCAN: usize = 5_000;
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_LINE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_TURNS_PER_IMPORTED_SESSION: usize = 200;
pub const MAX_ITEMS_PER_IMPORTED_TURN: usize = 64;
pub const MAX_TEXT_ITEM_BYTES: usize = 192 * 1024;

#[derive(Debug, Error)]
pub enum ImportParserError {
    #[error("failed reading external session file: {0}")]
    Io(#[from] std::io::Error),
    #[error("external session file exceeded size bound")]
    Oversized,
    #[error("unsupported external session format: {0}")]
    Unsupported(String),
    #[error("malformed external session record: {0}")]
    Malformed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredExternalSession {
    pub harness_id: String,
    pub binding_id: String,
    pub external_session_id: String,
    pub source_path: Option<PathBuf>,
    pub source_cwd: Option<String>,
    pub title_hint: Option<String>,
    pub mtime_ms: i64,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedImportedItem {
    pub kind: String,
    pub lifecycle: ItemLifecycle,
    pub tool_state: Option<ToolState>,
    pub payload: NormalizedPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedImportedTurn {
    pub native_turn_id: Option<String>,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub items: Vec<ParsedImportedItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedImportedSession {
    pub external_session_id: String,
    pub title: Option<String>,
    pub source_cwd: Option<String>,
    pub model_id: Option<String>,
    pub harness_version: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub truncated: bool,
    pub turns: Vec<ParsedImportedTurn>,
}
