use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, params};
use sage_acp_core::redact_prose_hiding_paths;
use sage_acp_protocol::intent::NormalizedPayload;
use sage_acp_store::{TextRole, decode_payload};
use sage_core::{error::AppResult, text::clip_utf8, time::now_millis};
use sage_db::{database::Database, query::Query};

use super::{
    DelegatedSubthreadRead, DelegatedSubthreadSummary, DelegationStoreError, DeliveryState,
    MAX_READ_OUTPUT_BYTES, SubthreadAnswer, SubthreadEventSummary,
    store_queries::delegated_subthread_in,
};

const MIN_READ_OUTPUT_BYTES: usize = 1_024;
const MAX_EVENTS_PER_PAGE: usize = 64;
const MAX_EVENT_SUMMARY_BYTES: usize = 512;
const MAX_CURSOR_BYTES: usize = 256;

pub struct ReadSubthreadQuery<'a> {
    pub project_id: &'a str,
    pub parent_chat_id: &'a str,
    pub child_chat_id: &'a str,
    pub cursor: Option<&'a str>,
    pub max_bytes: usize,
    pub include_answer: bool,
    pub include_events: bool,
    pub include_files: bool,
}

pub fn read_delegated_subthread_paged(
    database: &Database,
    query: ReadSubthreadQuery<'_>,
) -> Result<DelegatedSubthreadRead, DelegationStoreError> {
    let max_bytes = query
        .max_bytes
        .clamp(MIN_READ_OUTPUT_BYTES, MAX_READ_OUTPUT_BYTES);
    let child = params![query.project_id, query.child_chat_id];
    let connection = database.connection();
    let mut summary = delegated_subthread_in(&connection, query.project_id, query.child_chat_id)?
        .filter(|summary| summary.parent_chat_id == query.parent_chat_id)
        .ok_or(DelegationStoreError::NotFound)?;
    let revision: i64 = connection.one(
        "SELECT projection_revision FROM chats WHERE project_id=?1 AND id=?2",
        child,
        |row| row.get(0),
    )?;
    let after = match query.cursor {
        Some(cursor) => admit_cursor(&connection, &query, cursor, revision)?,
        None => 0,
    };
    let answer = if query.include_answer {
        latest_answer(&connection, &query, &summary, max_bytes)?
    } else {
        None
    };
    let mut events = if query.include_events {
        events_after(&connection, &query, after)?
    } else {
        Vec::new()
    };
    let has_more = events.len() > MAX_EVENTS_PER_PAGE;
    events.truncate(MAX_EVENTS_PER_PAGE);
    let last_seq = events.last().map_or(after, |(seq, _)| *seq);
    let changed_files = if query.include_files {
        connection.rows(
            "SELECT DISTINCT w.relative_path FROM acp_agent_file_writes w
             JOIN agent_sessions s ON s.id = w.session_id
             WHERE s.project_id=?1 AND s.chat_id=?2 ORDER BY w.relative_path ASC LIMIT 64",
            child,
            |row| row.get(0),
        )?
    } else {
        Vec::new()
    };
    drop(connection);

    if query.include_answer && summary.settle_generation > 0 {
        database.write_connection()?.run(
            "UPDATE delegated_subthreads
             SET acked_generation = MIN(settle_generation, MAX(acked_generation, ?3)),
                 updated_at = ?4
             WHERE project_id=?1 AND child_chat_id=?2",
            params![
                query.project_id,
                query.child_chat_id,
                summary.settle_generation,
                now_millis()
            ],
        )?;
        summary.acked_generation = summary.acked_generation.max(summary.settle_generation);
        summary.delivery_state = DeliveryState::of(&summary);
    }

    Ok(DelegatedSubthreadRead {
        summary,
        answer,
        events: events.into_iter().map(|(_, event)| event).collect(),
        next_cursor: Some(encode_cursor(revision, last_seq)),
        has_more,
        changed_files,
    })
}

fn admit_cursor(
    connection: &Connection,
    query: &ReadSubthreadQuery<'_>,
    cursor: &str,
    revision: i64,
) -> Result<i64, DelegationStoreError> {
    let (cursor_revision, after) = decode_cursor(cursor)?;
    let oldest: Option<i64> = connection.one(
        concat!(
            "SELECT MIN(i.rowid) FROM items i
             WHERE i.project_id=?1 AND i.chat_id=?2 AND i.origin='primary' AND ",
            sage_acp_store::visible_turn!("i.session_id", "i.turn_id")
        ),
        params![query.project_id, query.child_chat_id],
        |row| row.get(0),
    )?;
    let before_oldest = oldest.map_or(0, |oldest| oldest.saturating_sub(1));
    if cursor_revision > revision || (after > 0 && after < before_oldest) {
        return Err(DelegationStoreError::CursorExpired {
            reset_cursor: encode_cursor(revision, before_oldest),
        });
    }
    Ok(after)
}

fn latest_answer(
    connection: &Connection,
    query: &ReadSubthreadQuery<'_>,
    summary: &DelegatedSubthreadSummary,
    max_bytes: usize,
) -> AppResult<Option<SubthreadAnswer>> {
    let latest: Option<(String, String)> = connection.maybe(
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
        |row| row.try_into(),
    )?;
    Ok(latest.and_then(|(turn_id, payload)| {
        let (NormalizedPayload::Text { text, .. }, None | Some(TextRole::Assistant)) =
            decode_payload(&payload).ok()?
        else {
            return None;
        };
        Some(SubthreadAnswer {
            turn_id,
            generation: summary.settle_generation,
            text: redact("subthreadRead", text.as_str(), max_bytes),
            truncated: text.as_str().len() > max_bytes,
        })
    }))
}

fn events_after(
    connection: &Connection,
    query: &ReadSubthreadQuery<'_>,
    after: i64,
) -> AppResult<Vec<(i64, SubthreadEventSummary)>> {
    connection.rows(
        concat!(
            "SELECT i.rowid, i.kind, i.created_at, i.payload_json FROM items i
             WHERE i.project_id=?1 AND i.chat_id=?2 AND i.origin='primary'
               AND i.rowid > ?3 AND i.payload_bytes <= 262144
               AND ",
            sage_acp_store::visible_turn!("i.session_id", "i.turn_id"),
            " ORDER BY i.rowid ASC LIMIT ?4"
        ),
        params![
            query.project_id,
            query.child_chat_id,
            after,
            (MAX_EVENTS_PER_PAGE + 1) as i64
        ],
        |row| {
            let (seq, kind, at, payload): (i64, String, i64, String) = row.try_into()?;
            let event = SubthreadEventSummary {
                seq: seq.to_string(),
                kind: event_kind(&kind).to_owned(),
                at,
                summary: event_summary(&kind, &payload),
            };
            Ok((seq, event))
        },
    )
}

fn redact(field: &'static str, text: &str, max_bytes: usize) -> String {
    let clipped = clip_utf8(text, max_bytes);
    redact_prose_hiding_paths(field, clipped, max_bytes).unwrap_or_else(|_| clipped.to_owned())
}

fn event_kind(kind: &str) -> &'static str {
    match kind {
        "text" => "assistantText",
        "toolCall" | "toolUpdateResult" => "toolCall",
        "permissionRequest" => "approvalAsked",
        _ => "turnSettled",
    }
}

fn event_summary(kind: &str, payload: &str) -> String {
    let payload = decode_payload(payload).map(|(payload, _)| payload);
    let text = match &payload {
        Ok(NormalizedPayload::Text { text, .. }) => text.as_str(),
        Ok(NormalizedPayload::Error { message, .. }) => message.as_str(),
        _ => kind,
    };
    redact("subthreadEvent", text, MAX_EVENT_SUMMARY_BYTES)
}

pub fn encode_cursor(projection_revision: i64, item_ordinal: i64) -> String {
    URL_SAFE_NO_PAD.encode(format!("r{projection_revision}:i{item_ordinal}"))
}

fn decode_cursor(cursor: &str) -> Result<(i64, i64), DelegationStoreError> {
    let parse = || {
        let bytes = URL_SAFE_NO_PAD
            .decode(Some(cursor).filter(|cursor| cursor.len() <= MAX_CURSOR_BYTES)?)
            .ok()?;
        let (revision, ordinal) = std::str::from_utf8(&bytes).ok()?.split_once(':')?;
        let revision = revision.strip_prefix('r')?.parse::<i64>().ok()?;
        let ordinal = ordinal.strip_prefix('i')?.parse::<i64>().ok()?;
        (revision >= 0 && ordinal >= 0).then_some((revision, ordinal))
    };
    parse().ok_or_else(|| DelegationStoreError::InvalidInput("Malformed read cursor".into()))
}
