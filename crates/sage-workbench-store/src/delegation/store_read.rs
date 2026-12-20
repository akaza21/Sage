use rusqlite::{OptionalExtension, params};
use sage_acp_core::redact_prose_hiding_paths;
use sage_acp_protocol::intent::NormalizedPayload;
use sage_acp_store::{TextRole, decode_payload};
use sage_core::time::now_millis;
use sage_db::{database::Database, error::SqliteResultExt};

use super::{
    DelegatedSubthreadRead, DelegationStoreError, MAX_READ_OUTPUT_BYTES, SubthreadAnswer,
    SubthreadEventSummary, store_queries::list_delegated_subthreads_in,
};

const MIN_READ_OUTPUT_BYTES: usize = 1_024;
const MAX_EVENTS_PER_PAGE: usize = 64;
const MAX_EVENT_SUMMARY_BYTES: usize = 512;
const MAX_ARTIFACTS_PER_READ: usize = 32;

pub struct ReadSubthreadQuery<'a> {
    pub project_id: &'a str,
    pub parent_chat_id: &'a str,
    pub child_chat_id: &'a str,
    pub cursor: Option<&'a str>,
    pub max_bytes: usize,
    pub include_answer: bool,
    pub include_events: bool,
    pub include_files: bool,
    pub include_artifacts: bool,
    pub artifacts: Vec<String>,
}

pub fn read_delegated_subthread_paged(
    database: &Database,
    query: ReadSubthreadQuery<'_>,
) -> Result<DelegatedSubthreadRead, DelegationStoreError> {
    let max_bytes = query
        .max_bytes
        .clamp(MIN_READ_OUTPUT_BYTES, MAX_READ_OUTPUT_BYTES);
    let connection = database.connection();
    let list = list_delegated_subthreads_in(
        &connection,
        query.project_id,
        Some(query.parent_chat_id),
        false,
    )?;
    let mut summary = list
        .into_iter()
        .find(|item| item.child_chat_id == query.child_chat_id)
        .ok_or(DelegationStoreError::NotFound)?;

    let projection_revision: i64 = connection
        .query_row(
            "SELECT projection_revision FROM chats WHERE project_id=?1 AND id=?2",
            params![query.project_id, query.child_chat_id],
            |row| row.get(0),
        )
        .optional()
        .db()?
        .unwrap_or(0);

    let after_ordinal = if let Some(raw_cursor) = query.cursor {
        let (cursor_rev, cursor_ord) = decode_cursor(raw_cursor)?;
        let min_retained: Option<i64> = connection
            .query_row(
                concat!(
                    "SELECT MIN(i.rowid) FROM items i
                     WHERE i.project_id=?1 AND i.chat_id=?2 AND i.origin='primary' AND ",
                    sage_acp_store::visible_turn!("i.session_id", "i.turn_id")
                ),
                params![query.project_id, query.child_chat_id],
                |row| row.get(0),
            )
            .optional()
            .db()?
            .flatten();
        if cursor_rev > projection_revision
            || min_retained.is_some_and(|min_id| cursor_ord > 0 && cursor_ord < min_id - 1)
        {
            let reset_ord = min_retained.map_or(0, |min_id| min_id.saturating_sub(1));
            return Err(DelegationStoreError::CursorExpired {
                reset_cursor: encode_cursor(projection_revision, reset_ord),
            });
        }
        cursor_ord
    } else {
        0
    };

    let answer = if query.include_answer {
        let latest: Option<(String, String)> = connection
            .query_row(
                concat!(
                    "SELECT i.turn_id, i.payload_json FROM items i
                     JOIN turns t ON t.id = i.turn_id
                     WHERE i.project_id=?1 AND i.chat_id=?2 AND i.origin='primary' AND i.kind='text'
                       AND i.payload_bytes <= 262144
                       AND ",
                    sage_acp_store::visible_turn!("i.session_id", "i.turn_id"),
                    " ORDER BY t.created_at DESC, t.ordinal DESC, i.ordinal DESC LIMIT 1"
                ),
                params![query.project_id, query.child_chat_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .db()?;
        latest.and_then(|(turn_id, json)| {
            let (decoded, role) = decode_payload(&json).ok()?;
            match (decoded, role) {
                (NormalizedPayload::Text { text, .. }, None | Some(TextRole::Assistant)) => {
                    let raw = text.as_str();
                    let truncated = raw.len() > max_bytes;
                    let clipped = clip_utf8(raw, max_bytes);
                    let redacted = redact_prose_hiding_paths("subthreadRead", clipped, max_bytes)
                        .unwrap_or_else(|_| clipped.to_owned());
                    Some(SubthreadAnswer {
                        turn_id,
                        generation: summary.settle_generation,
                        text: redacted,
                        truncated,
                    })
                }
                _ => None,
            }
        })
    } else {
        None
    };

    let mut events = Vec::new();
    let mut last_seq = after_ordinal;
    let mut has_more = false;
    if query.include_events {
        let mut stmt = connection
            .prepare(concat!(
                "SELECT i.rowid, i.kind, i.created_at, i.payload_json
                 FROM items i
                 WHERE i.project_id=?1 AND i.chat_id=?2 AND i.origin='primary'
                   AND i.rowid > ?3 AND i.payload_bytes <= 262144
                   AND ",
                sage_acp_store::visible_turn!("i.session_id", "i.turn_id"),
                " ORDER BY i.rowid ASC LIMIT ?4"
            ))
            .db()?;
        let rows: Vec<(i64, String, i64, String)> = stmt
            .query_map(
                params![
                    query.project_id,
                    query.child_chat_id,
                    after_ordinal,
                    (MAX_EVENTS_PER_PAGE + 1) as i64
                ],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?;
        if rows.len() > MAX_EVENTS_PER_PAGE {
            has_more = true;
        }
        for (rowid, kind, at, payload_json) in rows.into_iter().take(MAX_EVENTS_PER_PAGE) {
            last_seq = rowid;
            events.push(SubthreadEventSummary {
                seq: rowid.to_string(),
                kind: map_event_kind(&kind).to_owned(),
                at,
                summary: summarize_event_payload(&kind, &payload_json),
            });
        }
    }
    let next_cursor = Some(encode_cursor(projection_revision, last_seq));

    let changed_files = if query.include_files {
        let mut file_stmt = connection
            .prepare(
                "SELECT DISTINCT w.relative_path FROM acp_agent_file_writes w
                 JOIN agent_sessions s ON s.id = w.session_id
                 WHERE s.project_id=?1 AND s.chat_id=?2 ORDER BY w.relative_path ASC LIMIT 64",
            )
            .db()?;
        file_stmt
            .query_map(params![query.project_id, query.child_chat_id], |row| {
                row.get::<_, String>(0)
            })
            .db()?
            .collect::<Result<Vec<_>, _>>()
            .db()?
    } else {
        Vec::new()
    };

    let artifacts = if query.include_artifacts {
        query
            .artifacts
            .into_iter()
            .take(MAX_ARTIFACTS_PER_READ)
            .collect()
    } else {
        Vec::new()
    };
    drop(connection);

    let acknowledged_generation = if query.include_answer && summary.settle_generation > 0 {
        let now = now_millis();
        let conn = database.write_connection()?;
        conn.execute(
            "UPDATE delegated_subthreads
             SET acked_generation = MIN(settle_generation, MAX(acked_generation, ?3)),
                 updated_at = ?4
             WHERE project_id=?1 AND child_chat_id=?2",
            params![
                query.project_id,
                query.child_chat_id,
                summary.settle_generation,
                now
            ],
        )
        .db()?;
        summary.acked_generation = summary.acked_generation.max(summary.settle_generation);
        summary.delivery_state = super::DeliveryState::derive(
            summary.state,
            summary.wake_mode,
            summary.settle_generation,
            summary.notified_generation,
            summary.acked_generation,
        );
        summary.acked_generation
    } else {
        summary.acked_generation
    };

    Ok(DelegatedSubthreadRead {
        summary,
        answer,
        events,
        next_cursor,
        has_more,
        changed_files,
        artifacts,
        acknowledged_generation,
    })
}

fn map_event_kind(kind: &str) -> &'static str {
    match kind {
        "text" => "assistantText",
        "toolCall" | "toolUpdateResult" => "toolCall",
        "permissionRequest" => "approvalAsked",
        _ => "turnSettled",
    }
}

fn summarize_event_payload(kind: &str, payload_json: &str) -> String {
    let raw = match decode_payload(payload_json).ok().map(|(p, _)| p) {
        Some(NormalizedPayload::Text { text, .. }) => text.as_str().to_owned(),
        Some(NormalizedPayload::Error { message, .. }) => message.as_str().to_owned(),
        _ => kind.to_owned(),
    };
    let clipped = clip_utf8(&raw, MAX_EVENT_SUMMARY_BYTES);
    redact_prose_hiding_paths("subthreadEvent", clipped, MAX_EVENT_SUMMARY_BYTES)
        .unwrap_or_else(|_| clipped.to_owned())
}

fn clip_utf8(raw: &str, max_bytes: usize) -> &str {
    let mut end = raw.len().min(max_bytes);
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    &raw[..end]
}

pub fn encode_cursor(projection_revision: i64, item_ordinal: i64) -> String {
    let raw = format!("r{projection_revision}:i{item_ordinal}");
    base64url_encode(raw.as_bytes())
}

pub fn decode_cursor(cursor: &str) -> Result<(i64, i64), DelegationStoreError> {
    let bytes = base64url_decode(cursor)
        .ok_or_else(|| DelegationStoreError::InvalidInput("Malformed read cursor".into()))?;
    let text = String::from_utf8(bytes)
        .map_err(|_| DelegationStoreError::InvalidInput("Malformed read cursor".into()))?;
    let (rev_part, ord_part) = text
        .split_once(':')
        .ok_or_else(|| DelegationStoreError::InvalidInput("Malformed read cursor".into()))?;
    let rev = rev_part
        .strip_prefix('r')
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|v| *v >= 0)
        .ok_or_else(|| DelegationStoreError::InvalidInput("Malformed read cursor".into()))?;
    let ord = ord_part
        .strip_prefix('i')
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|v| *v >= 0)
        .ok_or_else(|| DelegationStoreError::InvalidInput("Malformed read cursor".into()))?;
    Ok((rev, ord))
}

const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn base64url_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((n >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(n & 0x3f) as usize] as char);
        }
    }
    out
}

fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() || bytes.len() % 4 == 1 || bytes.len() > 256 {
        return None;
    }
    let mut out = Vec::with_capacity((bytes.len() * 3) / 4);
    for chunk in bytes.chunks(4) {
        let mut vals = [0u32; 4];
        for (i, &b) in chunk.iter().enumerate() {
            vals[i] = match b {
                b'A'..=b'Z' => u32::from(b - b'A'),
                b'a'..=b'z' => u32::from(b - b'a' + 26),
                b'0'..=b'9' => u32::from(b - b'0' + 52),
                b'-' => 62,
                b'_' => 63,
                _ => return None,
            };
        }
        let n = (vals[0] << 18) | (vals[1] << 12) | (vals[2] << 6) | vals[3];
        out.push(((n >> 16) & 0xff) as u8);
        if chunk.len() > 2 {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if chunk.len() > 3 {
            out.push((n & 0xff) as u8);
        }
    }
    Some(out)
}
