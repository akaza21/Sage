//! Read-only headroom/dedup queries, Codex `state_5.sqlite` reader, and payload helpers
//! for materialized session import.

use std::{path::Path, time::Duration};

use rusqlite::{Connection, OpenFlags, Transaction, params, types::ValueRef};
use sage_acp_protocol::{contract::SafeText, intent::NormalizedPayload};
use sage_core::{limits::LIMITS, text::clip_utf8};

use super::{
    CodexStateThreadMeta, ExistingImportRecord, IMPORT_HEADROOM_PERCENT, ImportHeadroomState,
    MAX_TEXT_ITEM_BYTES, MaterializeImportCommand,
};
use crate::store::{StoreError, item_ingress::EncodedItemPayload, rows::Rows};

const MAX_CODEX_STATE_THREADS: usize = 5_000;
const TRUNCATED_SUFFIX: &str = "\n… [truncated on import]";

const fn headroom_cap_u64(limit: u64) -> u64 {
    limit.saturating_mul(IMPORT_HEADROOM_PERCENT) / 100
}

const fn cap_i64(limit: u64) -> i64 {
    headroom_cap_u64(limit) as i64
}

pub(super) fn import_headroom_check_in(
    connection: &Connection,
    project_id: Option<&str>,
) -> Result<ImportHeadroomState, StoreError> {
    let l = &LIMITS.durable;
    let g: (i64, i64, i64, i64, i64, i64) = connection.one(
        "SELECT chat_count,session_count,turn_count,item_count,item_bytes,shared_payload_bytes
         FROM acp_store_usage WHERE singleton=1",
        [],
    )?;
    if g.0 >= cap_i64(l.chats_global)
        || g.1 >= cap_i64(l.sessions_global)
        || g.2 >= cap_i64(l.turns_global)
        || g.3 >= cap_i64(l.items_global)
        || g.4 >= cap_i64(l.item_bytes_global)
        || g.5 >= cap_i64(l.shared_payload_bytes_global)
    {
        return Ok(ImportHeadroomState::GlobalLimitReached);
    }
    let page_size: i64 = connection.pragma_query_value(None, "page_size", |r| r.get(0))?;
    let page_count: i64 = connection.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let allocated = (page_size.max(0) as u64).saturating_mul(page_count.max(0) as u64);
    if allocated >= headroom_cap_u64(LIMITS.migration.live_sqlite_bytes) {
        return Ok(ImportHeadroomState::GlobalLimitReached);
    }
    if let Some(pid) = project_id
        && let Some((c, s, t)) = connection.maybe::<(i64, i64, i64)>(
            "SELECT chat_count,session_count,turn_count FROM acp_project_usage WHERE project_id=?1",
            [pid],
        )?
        && (c >= cap_i64(l.chats_per_project)
            || s >= cap_i64(l.sessions_per_project)
            || t >= cap_i64(l.turns_per_project))
    {
        return Ok(ImportHeadroomState::ProjectLimitReached);
    }
    Ok(ImportHeadroomState::Available)
}

type ImportSourceRow = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
);

pub(super) fn lookup_import_source_in(
    connection: &Connection,
    binding_id: &str,
    external_session_id: &str,
) -> Result<Option<ExistingImportRecord>, StoreError> {
    let row: Option<ImportSourceRow> = connection.maybe(
        "SELECT source_key,binding_id,external_session_id,source_path,source_cwd,chat_id,purged
         FROM acp_import_sources WHERE binding_id=?1 AND external_session_id=?2",
        params![binding_id, external_session_id],
    )?;
    Ok(row.map(|r| ExistingImportRecord {
        source_key: r.0,
        binding_id: r.1,
        external_session_id: r.2,
        source_path: r.3,
        source_cwd: r.4,
        chat_id: r.5,
        purged: r.6 != 0,
    }))
}

pub(super) fn is_session_already_held_in(
    connection: &Connection,
    binding_id: &str,
    external_session_id: &str,
    include_deleted: bool,
) -> Result<bool, StoreError> {
    if let Some(rec) = lookup_import_source_in(connection, binding_id, external_session_id)?
        && (!rec.purged || !include_deleted)
    {
        return Ok(true);
    }
    Ok(connection.one(
        "SELECT EXISTS(SELECT 1 FROM agent_sessions WHERE external_session_id=?1
           AND (binding_id=?2 OR (?2='claude-code-sdk' AND binding_id='claude-agent-acp')))",
        params![external_session_id, binding_id],
    )?)
}

pub(super) fn read_codex_state_threads_ro(
    sqlite_path: &Path,
    limit: usize,
) -> Vec<CodexStateThreadMeta> {
    let limit = limit.clamp(1, MAX_CODEX_STATE_THREADS) as i64;
    let Ok(conn) = Connection::open_with_flags(
        sqlite_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return Vec::new();
    };
    let _ = conn.busy_timeout(Duration::from_millis(500));
    let Ok(mut stmt) = conn
        .prepare("SELECT id,title,cwd,updated_at FROM threads ORDER BY updated_at DESC LIMIT ?1")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([limit], |row| {
        let updated_at_ms = match row.get_ref(3)? {
            ValueRef::Integer(v) => normalize_epoch_ms(v),
            ValueRef::Real(v) => normalize_epoch_ms(v as i64),
            ValueRef::Text(bytes) => std::str::from_utf8(bytes)
                .ok()
                .and_then(|s| s.trim().parse::<i64>().ok().map(normalize_epoch_ms))
                .unwrap_or(0),
            _ => 0,
        };
        Ok(CodexStateThreadMeta {
            thread_id: row.get(0)?,
            title: row
                .get::<_, Option<String>>(1)?
                .filter(|t| !t.trim().is_empty()),
            cwd: row
                .get::<_, Option<String>>(2)?
                .filter(|c| !c.trim().is_empty()),
            updated_at_ms,
        })
    }) else {
        return Vec::new();
    };
    rows.filter_map(Result::ok)
        .filter(|m| !m.thread_id.is_empty() && m.thread_id.len() <= 512)
        .collect()
}

const fn normalize_epoch_ms(ts: i64) -> i64 {
    if ts <= 0 {
        0
    } else if ts < 10_000_000_000 {
        ts.saturating_mul(1_000)
    } else {
        ts
    }
}

pub(super) fn encode_import_payload(
    payload: &NormalizedPayload,
) -> Option<(EncodedItemPayload, bool)> {
    if let Ok(encoded) = EncodedItemPayload::encode(payload) {
        return Some((encoded, false));
    }
    let mut cloned = payload.clone();
    match &mut cloned {
        NormalizedPayload::UserPrompt { text } | NormalizedPayload::Text { text, .. } => {
            *text = clip_safe_text("text", text.as_str(), MAX_TEXT_ITEM_BYTES)?;
        }
        NormalizedPayload::ThoughtSummary { summary, .. } => {
            *summary = clip_safe_text("thoughtSummary", summary.as_str(), MAX_TEXT_ITEM_BYTES)?;
        }
        NormalizedPayload::Plan { summary } => {
            *summary = clip_safe_text("planSummary", summary.as_str(), MAX_TEXT_ITEM_BYTES)?;
        }
        NormalizedPayload::ToolCall {
            input_summary,
            output_summary,
            ..
        } => {
            if let Some(i) = input_summary.as_mut() {
                *i = clip_safe_text("toolInput", i.as_str(), 16 * 1024)?;
            }
            if let Some(o) = output_summary.as_mut() {
                *o = clip_safe_text("toolOutput", o.as_str(), 32 * 1024)?;
            }
        }
        _ => return None,
    }
    EncodedItemPayload::encode(&cloned)
        .ok()
        .map(|enc| (enc, true))
}

fn clip_safe_text<const MAX: usize>(
    field: &'static str,
    raw: &str,
    cap: usize,
) -> Option<SafeText<MAX>> {
    let head = clip_utf8(raw, cap.min(MAX).saturating_sub(TRUNCATED_SUFFIX.len()));
    SafeText::new(field, format!("{head}{TRUNCATED_SUFFIX}")).ok()
}

pub(super) fn bounded_opt(value: Option<&str>, max_bytes: usize) -> Option<String> {
    let trimmed = value?.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    let clipped = clip_utf8(trimmed, max_bytes);
    (!clipped.is_empty()).then(|| clipped.to_owned())
}

pub(super) fn upsert_import_source_in(
    tx: &Transaction<'_>,
    source_key: &str,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    cmd: &MaterializeImportCommand,
    counts: (i64, i64, bool, i64),
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO acp_import_sources(source_key,harness_id,binding_id,external_session_id,
         source_path,source_cwd,resolved_project_id,chat_id,session_id,source_mtime_ms,
         source_size_bytes,turns_imported,items_imported,truncated,purged,imported_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,0,?15)
         ON CONFLICT(binding_id,external_session_id) DO UPDATE SET
           source_key=excluded.source_key,harness_id=excluded.harness_id,
           source_path=excluded.source_path,source_cwd=excluded.source_cwd,
           resolved_project_id=excluded.resolved_project_id,chat_id=excluded.chat_id,
           session_id=excluded.session_id,source_mtime_ms=excluded.source_mtime_ms,
           source_size_bytes=excluded.source_size_bytes,turns_imported=excluded.turns_imported,
           items_imported=excluded.items_imported,truncated=excluded.truncated,
           purged=0,imported_at=excluded.imported_at",
        params![
            source_key,
            cmd.harness_id,
            cmd.binding_id,
            cmd.external_session_id,
            bounded_opt(cmd.source_path.as_deref(), 4096),
            bounded_opt(cmd.source_cwd.as_deref(), 4096),
            project_id,
            chat_id,
            session_id,
            cmd.source_mtime_ms.max(0),
            cmd.source_size_bytes.max(0),
            counts.0,
            counts.1,
            i64::from(counts.2),
            counts.3
        ],
    )?;
    Ok(())
}
