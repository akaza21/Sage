use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};

use sage_acp_core::{
    AdapterEgress, AdapterRuntimeError, EgressResolution, EgressToken, MessageFields, NativeRead,
    NativeRpcReply, NativeSessionSummary, NativeSessionsPage, OrAdapterError,
};

use super::super::handshake::request_frame;
use super::{StandardAcpRuntime, ingress::path_norm, outbound};
use sage_acp_core::normalized_label_text;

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
        self.require(|offers| offers.native_session_import)?;
        let cursor = cursor
            .as_deref()
            .filter(|cursor| !cursor.is_empty() && cursor.len() <= MAX_CURSOR_BYTES);
        let (id, egress) = self.list_sessions(cursor).or_operation()?;
        self.pending_native_read = Some(PendingNativeRead {
            request_id: id,
            excluded: excluded
                .iter()
                .take(MAX_LISTED_SESSIONS * 2)
                .cloned()
                .collect(),
        });
        Ok(egress)
    }

    pub(super) fn list_sessions(&mut self, cursor: Option<&str>) -> Option<(u64, AdapterEgress)> {
        let mut params = json!({"cwd": self.workspace_dir()?});
        if let Some(cursor) = cursor {
            params["cursor"] = json!(cursor);
        }
        let id = self
            .next_request_id
            .checked_add(1)
            .filter(|id| *id <= i64::MAX as u64)?;
        let frame = outbound(request_frame(id, "session/list", params)).ok()?;
        self.next_request_id = id;
        let token = EgressToken::native_rpc_continuation(id);
        Some((id, AdapterEgress::new(frame, token)))
    }

    pub(super) fn native_read_write(&mut self, id: u64, resolution: EgressResolution) -> bool {
        if !(self.pending_native_read.as_ref()).is_some_and(|pending| pending.request_id == id) {
            return false;
        }
        if resolution.is_undelivered() {
            self.pending_native_read = None;
        }
        if resolution == EgressResolution::DeliveryUnknown {
            self.delivery_unknown = Some(id);
        }
        true
    }

    pub(super) fn try_ingest_native_read_response(&mut self, value: &Value, bytes: usize) -> bool {
        let Some(pending) = self.pending_native_read.take_if(|pending| {
            value.get("method").is_none() && value.number("id") == Some(pending.request_id)
        }) else {
            return false;
        };
        let reply = if bytes > MAX_LIST_RESPONSE_BYTES {
            NativeRpcReply::TooLarge
        } else {
            parse_listed_sessions(
                value,
                &self.workspace_root,
                &self.additional_roots,
                &pending.excluded,
            )
            .map_or(NativeRpcReply::Rejected, NativeRpcReply::SessionsPage)
        };
        self.native_rpc_reply = Some(reply);
        true
    }
}

pub(super) fn parse_listed_sessions(
    value: &Value,
    workspace_root: &Path,
    additional_roots: &[PathBuf],
    excluded: &HashSet<String>,
) -> Option<NativeSessionsPage> {
    if value.get("error").is_some() {
        return None;
    }
    let result = value.get("result")?.as_object()?;
    let rows = result.get("sessions")?.as_array()?;
    let next_cursor = result
        .text("nextCursor")
        .filter(|cursor| !cursor.is_empty() && cursor.len() <= MAX_CURSOR_BYTES)
        .map(str::to_owned);

    let in_project = |cwd: &str| {
        path_norm::normalize_acp_path(cwd).is_some_and(|cwd| {
            std::iter::once(workspace_root)
                .chain(additional_roots.iter().map(PathBuf::as_path))
                .any(|root| path_norm::same_workspace_path(&cwd, root))
        })
    };
    let mut seen = HashSet::new();
    let sessions = rows
        .iter()
        .filter_map(|row| {
            let thread_id = row
                .text("sessionId")
                .filter(|id| !id.is_empty() && id.len() <= 512)?;
            if excluded.contains(thread_id)
                || !seen.insert(thread_id)
                || !in_project(row.text("cwd")?)
            {
                return None;
            }
            let title = row.text("title").and_then(|title| {
                normalized_label_text::<MAX_SESSION_TITLE_CHARS>("sessionTitle", title).ok()
            });
            Some(NativeSessionSummary {
                thread_id: thread_id.to_owned(),
                title: title.map_or("Imported session".to_owned(), |t| t.as_str().to_owned()),
                updated_at: row.get("updatedAt").map_or(0, parse_updated_at),
            })
        })
        .take(MAX_LISTED_SESSIONS)
        .collect();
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
    if bytes.len() < 19 || [bytes[4], bytes[7], bytes[13], bytes[16]] != *b"--::" {
        return None;
    }
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, min, sec) = (number(11..13)?, number(14..16)?, number(17..19)?);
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
