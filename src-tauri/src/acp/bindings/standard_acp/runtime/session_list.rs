//! Bounded `session/list` native import read with client-side normalized `cwd`
//! filtering (`MAX_LISTED_SESSIONS = 200`, never leaking raw native paths).

use std::collections::HashSet;

use serde_json::{Value, json};

use crate::acp::{
    bindings::{
        adapter::{AdapterEgress, AdapterRuntimeError, EgressResolution, EgressToken},
        codex::{NativeSessionSummary, NativeSessionsPage},
    },
    goal::{NativeRead, NativeRpcReply},
};

use super::super::sanitize::normalized_label_text;
use super::{StandardAcpRuntime, ingress::path_norm, outbound};

pub(super) const MAX_LISTED_SESSIONS: usize = 200;
const MAX_CURSOR_BYTES: usize = 1024;
const MAX_SESSION_TITLE_CHARS: usize = 200;
const MAX_LIST_RESPONSE_BYTES: usize = 512 * 1024;

pub(super) struct PendingNativeRead {
    pub(super) request_id: u64,
    pub(super) excluded: HashSet<String>,
}

impl StandardAcpRuntime {
    pub(super) fn native_read_command(
        &mut self,
        read: &NativeRead,
    ) -> Result<AdapterEgress, AdapterRuntimeError> {
        if self.delivery_unknown.is_some() || self.pending_native_read.is_some() {
            return Err(AdapterRuntimeError::Operation);
        }
        let NativeRead::ImportableSessions { cursor, excluded } = read else {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        };
        if !self
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.native_session_import)
        {
            return Err(AdapterRuntimeError::UnsupportedCommand);
        }
        let cwd_path = sage_core::win32_path::simplified(&self.workspace_root);
        let cwd = cwd_path.to_str().ok_or(AdapterRuntimeError::Operation)?;
        let id = self
            .next_request_id
            .checked_add(1)
            .filter(|id| *id <= i64::MAX as u64)
            .ok_or(AdapterRuntimeError::Operation)?;
        let mut params = json!({ "cwd": cwd });
        if let Some(cursor) = cursor
            .as_deref()
            .filter(|c| !c.is_empty() && c.len() <= MAX_CURSOR_BYTES)
        {
            params["cursor"] = Value::String(cursor.to_owned());
        }
        let frame = outbound(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "session/list",
            "params": params
        }))?;
        self.next_request_id = id;
        self.pending_native_read = Some(PendingNativeRead {
            request_id: id,
            excluded: excluded
                .iter()
                .take(MAX_LISTED_SESSIONS * 2)
                .cloned()
                .collect(),
        });
        Ok(AdapterEgress::new(
            frame,
            EgressToken::native_rpc_continuation(id),
        ))
    }

    pub(super) fn native_read_write(&mut self, id: u64, resolution: EgressResolution) -> bool {
        let Some(pending) = &self.pending_native_read else {
            return false;
        };
        if pending.request_id != id {
            return false;
        }
        if matches!(
            resolution,
            EgressResolution::QueueRejected
                | EgressResolution::WriteZeroBytes
                | EgressResolution::DeliveryUnknown
        ) {
            self.pending_native_read = None;
        }
        if resolution == EgressResolution::DeliveryUnknown {
            self.delivery_unknown = Some(id);
        }
        true
    }

    pub(super) fn try_ingest_native_read_response(&mut self, value: &Value, bytes: usize) -> bool {
        let Some(pending) = &self.pending_native_read else {
            return false;
        };
        if value.get("method").is_some()
            || value.get("id").and_then(Value::as_u64) != Some(pending.request_id)
        {
            return false;
        }
        let pending = self
            .pending_native_read
            .take()
            .expect("pending native read");
        let reply = if bytes > MAX_LIST_RESPONSE_BYTES {
            NativeRpcReply::TooLarge
        } else {
            match parse_listed_sessions(
                value,
                &self.workspace_root,
                &self.additional_roots,
                &pending.excluded,
            ) {
                Some(page) => NativeRpcReply::SessionsPage(page),
                None => NativeRpcReply::Rejected,
            }
        };
        self.native_rpc_reply = Some(reply);
        true
    }
}

pub(super) fn parse_listed_sessions(
    value: &Value,
    workspace_root: &std::path::Path,
    additional_roots: &[std::path::PathBuf],
    excluded: &HashSet<String>,
) -> Option<NativeSessionsPage> {
    if value.get("error").is_some() {
        return None;
    }
    let result = value.get("result")?.as_object()?;
    let rows = result.get("sessions")?.as_array()?;
    let next_cursor = result
        .get("nextCursor")
        .and_then(Value::as_str)
        .filter(|cursor| !cursor.is_empty() && cursor.len() <= MAX_CURSOR_BYTES)
        .map(str::to_owned);

    let mut seen = HashSet::new();
    let mut sessions = Vec::new();
    for row in rows {
        if sessions.len() >= MAX_LISTED_SESSIONS {
            break;
        }
        let Some(row) = row.as_object() else {
            continue;
        };
        let Some(thread_id) = row
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty() && id.len() <= 512)
        else {
            continue;
        };
        if excluded.contains(thread_id) || !seen.insert(thread_id.to_owned()) {
            continue;
        }
        // Always enforce client-side workspace filtering; never trust server cwd filtering alone.
        let Some(raw_cwd) = row.get("cwd").and_then(Value::as_str) else {
            continue;
        };
        let Some(normalized) = path_norm::normalize_acp_path(raw_cwd) else {
            continue;
        };
        let matches_root = path_norm::same_workspace_path(&normalized, workspace_root)
            || additional_roots
                .iter()
                .any(|root| path_norm::same_workspace_path(&normalized, root));
        if !matches_root {
            continue;
        }
        let raw_title = row
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("Imported session");
        let title = normalized_label_text::<MAX_SESSION_TITLE_CHARS>("sessionTitle", raw_title)
            .map(|safe| safe.as_str().to_owned())
            .unwrap_or_else(|_| "Imported session".to_owned());
        let updated_at = row.get("updatedAt").map(parse_updated_at).unwrap_or(0);
        sessions.push(NativeSessionSummary {
            thread_id: thread_id.to_owned(),
            title,
            updated_at,
        });
    }
    Some(NativeSessionsPage {
        sessions,
        next_cursor,
    })
}

fn parse_updated_at(value: &Value) -> i64 {
    value
        .as_i64()
        .map(|ts| if ts > 10_000_000_000 { ts / 1_000 } else { ts })
        .or_else(|| value.as_str().and_then(parse_rfc3339_seconds))
        .unwrap_or(0)
}

pub(in super::super) fn parse_rfc3339_seconds(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 19
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year: i64 = text.get(0..4)?.parse().ok()?;
    let month: i64 = text.get(5..7)?.parse().ok()?;
    let day: i64 = text.get(8..10)?.parse().ok()?;
    let hour: i64 = text.get(11..13)?.parse().ok()?;
    let min: i64 = text.get(14..16)?.parse().ok()?;
    let sec: i64 = text.get(17..19)?.parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&min)
        || !(0..=60).contains(&sec)
    {
        return None;
    }
    let (y, m) = if month <= 2 {
        (year - 1, month + 9)
    } else {
        (year, month - 3)
    };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let base = days * 86_400 + hour * 3600 + min * 60 + sec.min(59);
    let offset = parse_rfc3339_offset(&text[19..])?;
    Some(base - offset)
}

fn parse_rfc3339_offset(tail: &str) -> Option<i64> {
    let rest = if let Some(frac) = tail.strip_prefix('.') {
        let digits = frac.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        &frac[digits..]
    } else {
        tail
    };
    if rest.is_empty() || rest == "Z" || rest == "z" {
        return Some(0);
    }
    let bytes = rest.as_bytes();
    if bytes.len() != 6 || (bytes[0] != b'+' && bytes[0] != b'-') || bytes[3] != b':' {
        return None;
    }
    let sign = if bytes[0] == b'+' { 1i64 } else { -1i64 };
    let oh: i64 = rest.get(1..3)?.parse().ok()?;
    let om: i64 = rest.get(4..6)?.parse().ok()?;
    if !(0..=23).contains(&oh) || !(0..=59).contains(&om) {
        return None;
    }
    Some(sign * (oh * 3600 + om * 60))
}
