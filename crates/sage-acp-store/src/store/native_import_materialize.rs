//! Materialized multi-harness session import into `turns`/`items` and `acp_import_sources`.

mod queries;

use std::path::Path;

use rusqlite::{Connection, Transaction, params};
use sage_acp_protocol::{
    contract::{SageAgentSessionId, SageChatId, SageItemId, SageProjectId, SageTurnId},
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState},
};
use sage_core::limits::LIMITS;

use self::queries::{
    bounded_opt, encode_import_payload, import_headroom_check_in, is_session_already_held_in,
    lookup_import_source_in, read_codex_state_threads_ro, upsert_import_source_in,
};
use super::{
    StoreError,
    chat_change::ChatChange,
    facts::hex_digest,
    item_ingress::EncodedItemPayload,
    rows::Rows,
    session_head::{HeadSession, NativeThread, install_head},
    thread_summary_sync::sync_dirty_thread_summaries_in,
    usage::{self, Growth},
};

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
    let key = format!("{harness_id}:{external_session_id}");
    if key.len() <= 640 {
        key
    } else {
        format!("{harness_id}:{}", hex_digest(key.as_bytes()))
    }
}

pub fn import_headroom_check(
    connection: &Connection,
    project_id: Option<&str>,
) -> Result<ImportHeadroomState, StoreError> {
    import_headroom_check_in(connection, project_id)
}

pub fn lookup_import_source(
    connection: &Connection,
    binding_id: &str,
    external_session_id: &str,
) -> Result<Option<ExistingImportRecord>, StoreError> {
    lookup_import_source_in(connection, binding_id, external_session_id)
}

pub fn is_session_already_held(
    connection: &Connection,
    binding_id: &str,
    external_session_id: &str,
    include_deleted: bool,
) -> Result<bool, StoreError> {
    is_session_already_held_in(connection, binding_id, external_session_id, include_deleted)
}

pub fn import_source_path_for_external(
    connection: &Connection,
    binding_id: &str,
    external_session_id: &str,
) -> Result<Option<String>, StoreError> {
    Ok(connection.maybe(
        "SELECT source_path FROM acp_import_sources
         WHERE binding_id=?1 AND external_session_id=?2 AND source_path IS NOT NULL",
        params![binding_id, external_session_id],
    )?)
}

pub fn read_codex_state_threads(sqlite_path: &Path, limit: usize) -> Vec<CodexStateThreadMeta> {
    read_codex_state_threads_ro(sqlite_path, limit)
}

struct PreparedItem {
    kind: &'static str,
    lifecycle: &'static str,
    tool_state: Option<&'static str>,
    encoded: EncodedItemPayload,
}

struct PreparedTurn {
    native_turn_id: Option<String>,
    started_at_ms: i64,
    ended_at_ms: i64,
    items: Vec<PreparedItem>,
}

pub fn materialize_imported_session_in(
    tx: &Transaction<'_>,
    project_id: &SageProjectId,
    chat_id: &SageChatId,
    cmd: &MaterializeImportCommand,
    now_millis: i64,
) -> Result<MaterializedImportOutcome, StoreError> {
    if is_session_already_held_in(
        tx,
        &cmd.binding_id,
        &cmd.external_session_id,
        cmd.include_deleted,
    )? {
        return Err(StoreError::Conflict("importedSession"));
    }
    match import_headroom_check_in(tx, Some(project_id.as_str()))? {
        ImportHeadroomState::Available => {}
        ImportHeadroomState::ProjectLimitReached => {
            return Err(StoreError::Capacity {
                resource: "importHeadroomProject",
                limit: IMPORT_HEADROOM_PERCENT,
            });
        }
        ImportHeadroomState::GlobalLimitReached => {
            return Err(StoreError::Capacity {
                resource: "importHeadroomGlobal",
                limit: IMPORT_HEADROOM_PERCENT,
            });
        }
    }
    validate_identity(cmd)?;
    let created_at = if cmd.created_at_ms > 0 {
        cmd.created_at_ms
    } else {
        now_millis
    };
    let updated_at = cmd.updated_at_ms.max(created_at);
    let source_key = import_source_key(&cmd.harness_id, &cmd.external_session_id);
    let source_hash = &hex_digest(source_key.as_bytes())[..16];
    let (turns, truncated, total_items, total_bytes) = prepare_turns(cmd, created_at);
    let (p, c) = (project_id.as_str(), chat_id.as_str());

    let change = ChatChange::begin(tx, project_id, chat_id, updated_at)?;
    let version = bounded_opt(cmd.harness_version.as_deref(), 512);
    let model = bounded_opt(cmd.model_id.as_deref(), 512);
    let session_id = install_head(
        &change,
        HeadSession {
            binding_id: &cmd.binding_id,
            binding_digest: &cmd.binding_digest,
            harness_version: version.as_deref(),
            model_id: model.as_deref(),
            native: Some(NativeThread {
                external_session_id: &cmd.external_session_id,
                capabilities_json: &cmd.capabilities_json,
            }),
            resumes_session_id: None,
        },
    )?;
    let s = session_id.as_str();
    tx.execute(
        "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
         artifact_digest,started_at,terminal_at,exit_kind) VALUES(?1,?2,?3,1,'exited',NULL,?4,?5,'imported')",
        params![p, c, s, created_at, updated_at],
    )?;

    let growth = Growth {
        turns: turns.len() as i64,
        items: total_items,
        item_bytes: total_bytes,
        ..Growth::default()
    };
    if growth.turns > 0 || growth.items > 0 {
        usage::ensure_capacity(tx, s, growth)?;
    }
    let turn_targets = insert_turns_and_items(tx, p, c, s, source_hash, &turns)?;
    if growth.turns > 0 || growth.items > 0 {
        usage::record(tx, s, growth)?;
    }
    for (tid, native) in turn_targets {
        if let Some(id) =
            native.filter(|v| !v.is_empty() && v.len() <= 512 && !v.chars().any(char::is_control))
        {
            let fact = serde_json::json!({"nativeTurnId": id}).to_string();
            change
                .write(&session_id)
                .on_turn(tid.as_str())
                .fact("nativeTurnTarget", &fact)?;
        }
    }
    change.record(
        &session_id,
        "sessionImported",
        "committed",
        serde_json::json!({"sourceKey": source_key, "harnessId": cmd.harness_id, "turnsImported": turns.len(), "truncated": truncated}),
    )?;
    upsert_import_source_in(
        tx,
        &source_key,
        p,
        c,
        s,
        cmd,
        (growth.turns, total_items, truncated, now_millis),
    )?;
    change.publish_quietly()?;
    sync_dirty_thread_summaries_in(tx, 16)?;
    Ok(MaterializedImportOutcome {
        session_id,
        turns_imported: turns.len(),
        items_imported: total_items as usize,
        truncated,
    })
}

fn insert_turns_and_items<'a>(
    tx: &Transaction<'_>,
    p: &str,
    c: &str,
    s: &str,
    source_hash: &str,
    turns: &'a [PreparedTurn],
) -> Result<Vec<(SageTurnId, Option<&'a str>)>, StoreError> {
    let mut targets = Vec::with_capacity(turns.len());
    for (ord, turn) in turns.iter().enumerate() {
        let tid = SageTurnId::new();
        let intent = format!("imp-{source_hash}-{ord}");
        tx.execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,
             state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES(?1,?2,?3,?4,1,?5,?6,'completed','correlated',0,?7,?8,?8)",
            params![tid.as_str(), p, c, s, ord as i64, intent, turn.started_at_ms, turn.ended_at_ms],
        )?;
        for (i_ord, item) in turn.items.iter().enumerate() {
            let iid = SageItemId::new();
            let (json, bytes, digest) = (
                item.encoded.json(),
                item.encoded.len() as i64,
                item.encoded.digest(),
            );
            tx.execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
                 origin,activity_id,kind,lifecycle,tool_state,external_item_id,payload_json,
                 payload_bytes,payload_digest,revision,created_at,updated_at,terminal_at)
                 VALUES(?1,?2,?3,?4,?5,1,?6,'primary',NULL,?7,?8,?9,NULL,?10,?11,?12,0,?13,?14,?14)",
                params![iid.as_str(), p, c, s, tid.as_str(), i_ord as i64, item.kind, item.lifecycle, item.tool_state, json, bytes, digest, turn.started_at_ms, turn.ended_at_ms],
            )?;
        }
        targets.push((tid, turn.native_turn_id.as_deref()));
    }
    Ok(targets)
}

fn validate_identity(cmd: &MaterializeImportCommand) -> Result<(), StoreError> {
    let hex_ok = cmd.binding_digest.len() == 64
        && cmd
            .binding_digest
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if cmd.binding_id.is_empty()
        || cmd.binding_id.len() > 512
        || cmd.harness_id.is_empty()
        || cmd.harness_id.len() > 128
        || cmd.external_session_id.is_empty()
        || cmd.external_session_id.len() > 512
        || !hex_ok
    {
        return Err(StoreError::Conflict("importIdentity"));
    }
    Ok(())
}

fn prepare_turns(
    cmd: &MaterializeImportCommand,
    fallback_ts: i64,
) -> (Vec<PreparedTurn>, bool, i64, i64) {
    let mut truncated = cmd.truncated;
    let slice = if cmd.turns.len() > MAX_IMPORT_TURNS_PER_SESSION {
        truncated = true;
        &cmd.turns[cmd.turns.len() - MAX_IMPORT_TURNS_PER_SESSION..]
    } else {
        &cmd.turns[..]
    };
    let max_items = MAX_ITEMS_PER_IMPORTED_TURN.min(LIMITS.wire.items_per_turn as usize);
    let max_bytes = LIMITS.wire.item_bytes_per_turn as i64;
    let (mut out, mut total_items, mut total_bytes) =
        (Vec::with_capacity(slice.len()), 0_i64, 0_i64);
    for turn in slice {
        let (mut items, mut turn_bytes) = (Vec::new(), 0_i64);
        truncated |= turn.items.len() > max_items;
        for raw in turn.items.iter().take(max_items) {
            if matches!(
                raw.payload,
                NormalizedPayload::Usage { .. } | NormalizedPayload::PermissionRequest { .. }
            ) {
                continue;
            }
            let Some((encoded, clipped)) = encode_import_payload(&raw.payload) else {
                continue;
            };
            truncated |= clipped;
            let bytes = encoded.len() as i64;
            if turn_bytes.saturating_add(bytes) > max_bytes {
                truncated = true;
                break;
            }
            let lifecycle = match raw.lifecycle {
                ItemLifecycle::Failed => ItemLifecycle::Failed,
                ItemLifecycle::Cancelled => ItemLifecycle::Cancelled,
                ItemLifecycle::Unsupported => ItemLifecycle::Unsupported,
                _ => ItemLifecycle::Completed,
            };
            let tool_state = matches!(raw.payload, NormalizedPayload::ToolCall { .. })
                .then(|| terminal_tool_state(raw.tool_state, lifecycle));
            turn_bytes += bytes;
            items.push(PreparedItem {
                kind: raw.payload.kind().as_str(),
                lifecycle: lifecycle.as_str(),
                tool_state,
                encoded,
            });
        }
        if items.is_empty() {
            continue;
        }
        let started_at_ms = if turn.started_at_ms > 0 {
            turn.started_at_ms
        } else {
            fallback_ts
        };
        let ended_at_ms = turn.ended_at_ms.max(started_at_ms);
        total_items += items.len() as i64;
        total_bytes += turn_bytes;
        out.push(PreparedTurn {
            native_turn_id: turn.native_turn_id.clone(),
            started_at_ms,
            ended_at_ms,
            items,
        });
    }
    (out, truncated, total_items, total_bytes)
}

fn terminal_tool_state(state: Option<ToolState>, lifecycle: ItemLifecycle) -> &'static str {
    match (state, lifecycle) {
        (Some(ToolState::Failed), _) | (_, ItemLifecycle::Failed) => ToolState::Failed.as_str(),
        (Some(ToolState::Cancelled), _) | (_, ItemLifecycle::Cancelled) => {
            ToolState::Cancelled.as_str()
        }
        (Some(ToolState::Declined), _) => ToolState::Declined.as_str(),
        _ => ToolState::Completed.as_str(),
    }
}
