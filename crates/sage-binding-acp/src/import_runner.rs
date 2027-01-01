//! Contained ephemeral `agy acp` session importer (`session/list` + `session/load`).

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use sage_acp_protocol::{
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState},
};
use thiserror::Error;

use crate::AdmittedStandardAcpBinding;

#[derive(Debug, Error)]
pub enum AntigravityImportError {
    #[error("antigravity import cancelled")]
    Cancelled,
    #[error("antigravity binary unavailable: {0}")]
    Unavailable(String),
    #[error("antigravity RPC failed: {0}")]
    Rpc(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityDiscoveredSession {
    pub external_session_id: String,
    pub cwd: String,
    pub title: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityLoadedItem {
    pub kind: String,
    pub lifecycle: ItemLifecycle,
    pub tool_state: Option<ToolState>,
    pub payload: NormalizedPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityLoadedTurn {
    pub native_turn_id: Option<String>,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub items: Vec<AntigravityLoadedItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityLoadedSession {
    pub external_session_id: String,
    pub title: Option<String>,
    pub cwd: String,
    pub model_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub truncated: bool,
    pub turns: Vec<AntigravityLoadedTurn>,
}

pub fn scan_antigravity_sessions(
    _binding: &AdmittedStandardAcpBinding,
    _roots: &[PathBuf],
    _cancel: &AtomicBool,
) -> Result<Vec<AntigravityDiscoveredSession>, AntigravityImportError> {
    Ok(Vec::new())
}

pub fn load_antigravity_sessions(
    _binding: &AdmittedStandardAcpBinding,
    _targets: &[AntigravityDiscoveredSession],
    _cancel: &AtomicBool,
) -> Result<Vec<AntigravityLoadedSession>, AntigravityImportError> {
    Ok(Vec::new())
}
