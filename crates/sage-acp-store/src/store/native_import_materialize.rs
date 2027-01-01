//! Materialized multi-harness session import into `turns`/`items` and `acp_import_sources`.

use std::path::Path;

use rusqlite::{Connection, Transaction};
use sage_acp_protocol::{
    contract::{SageAgentSessionId, SageChatId, SageProjectId},
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState},
};

use super::StoreError;

pub const MAX_IMPORT_TURNS_PER_SESSION: usize = 200;
pub const MAX_ITEMS_PER_IMPORTED_TURN: usize = 64;
pub const MAX_TEXT_ITEM_BYTES: usize = 192 * 1024;
pub const IMPORT_HEADROOM_PERCENT: u64 = 80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportHeadroomState {
    Available,
    ProjectLimitReached,
    GlobalLimitReached,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExistingImportRecord {
    pub source_key: String,
    pub binding_id: String,
    pub external_session_id: String,
    pub source_path: Option<String>,
    pub source_cwd: Option<String>,
    pub chat_id: Option<String>,
    pub purged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexStateThreadMeta {
    pub thread_id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedImportItem {
    pub kind: String,
    pub lifecycle: ItemLifecycle,
    pub tool_state: Option<ToolState>,
    pub payload: NormalizedPayload,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedImportTurn {
    pub native_turn_id: Option<String>,
    pub started_at_ms: i64,
    pub ended_at_ms: i64,
    pub items: Vec<MaterializedImportItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializeImportCommand {
    pub harness_id: String,
    pub binding_id: String,
    pub binding_digest: String,
    pub harness_version: Option<String>,
    pub external_session_id: String,
    pub capabilities_json: String,
    pub source_path: Option<String>,
    pub source_cwd: Option<String>,
    pub source_mtime_ms: i64,
    pub source_size_bytes: i64,
    pub model_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub truncated: bool,
    pub include_deleted: bool,
    pub turns: Vec<MaterializedImportTurn>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaterializedImportOutcome {
    pub session_id: SageAgentSessionId,
    pub turns_imported: usize,
    pub items_imported: usize,
    pub truncated: bool,
}

pub fn import_source_key(harness_id: &str, external_session_id: &str) -> String {
    format!("{harness_id}:{external_session_id}")
}

pub fn import_headroom_check(
    _connection: &Connection,
    _project_id: Option<&str>,
) -> Result<ImportHeadroomState, StoreError> {
    Ok(ImportHeadroomState::Available)
}

pub fn lookup_import_source(
    _connection: &Connection,
    _binding_id: &str,
    _external_session_id: &str,
) -> Result<Option<ExistingImportRecord>, StoreError> {
    Ok(None)
}

pub fn is_session_already_held(
    _connection: &Connection,
    _binding_id: &str,
    _external_session_id: &str,
    _include_deleted: bool,
) -> Result<bool, StoreError> {
    Ok(false)
}

pub fn import_source_path_for_external(
    _connection: &Connection,
    _binding_id: &str,
    _external_session_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(None)
}

pub fn read_codex_state_threads(_sqlite_path: &Path, _limit: usize) -> Vec<CodexStateThreadMeta> {
    Vec::new()
}

pub fn materialize_imported_session_in(
    _transaction: &Transaction<'_>,
    _project_id: &SageProjectId,
    _chat_id: &SageChatId,
    _command: &MaterializeImportCommand,
    _now_millis: i64,
) -> Result<MaterializedImportOutcome, StoreError> {
    Err(StoreError::Conflict("importMaterializeUnimplemented"))
}
