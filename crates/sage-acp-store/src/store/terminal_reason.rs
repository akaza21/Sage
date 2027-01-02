use rusqlite::{Transaction, params};

use sage_acp_protocol::{
    contract::RuntimeEpoch,
    lifecycle::{TurnTerminalOutcome, TurnTerminalReason},
};

use super::{StoreError, owner::Owner, rows::Rows};

const MESSAGE_LIMIT: u64 = 8192;

pub(super) fn record_in(
    transaction: &Transaction<'_>,
    owner: Owner<'_>,
    epoch: RuntimeEpoch,
    outcome: &TurnTerminalOutcome,
    now_millis: i64,
) -> Result<bool, StoreError> {
    bounded(outcome.message.as_deref(), "turnTerminalReasonMessage")?;
    bounded(
        outcome.remediation.as_deref(),
        "turnTerminalReasonRemediation",
    )?;
    let changed = transaction.execute(
        "INSERT OR IGNORE INTO acp_turn_terminal_reasons
         (project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,remediation,resets_at_ms,created_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
        params![
            owner.project,
            owner.chat,
            owner.session,
            owner.turn,
            epoch.get() as i64,
            outcome.reason.as_str(),
            outcome.message,
            outcome.remediation,
            outcome.resets_at_ms.filter(|ts| *ts > 0),
            now_millis
        ],
    )?;
    Ok(changed == 1)
}

/// A reason recovery can always record: blank text is dropped and longer
/// text is cut at a character boundary to the column limit.
pub(crate) fn recordable(outcome: TurnTerminalOutcome) -> TurnTerminalOutcome {
    TurnTerminalOutcome {
        reason: outcome.reason,
        message: recordable_text(outcome.message),
        remediation: recordable_text(outcome.remediation),
        resets_at_ms: outcome.resets_at_ms.filter(|ts| *ts > 0),
    }
}

fn recordable_text(value: Option<String>) -> Option<String> {
    let mut value = value.filter(|value| !value.trim().is_empty())?;
    let mut end = MESSAGE_LIMIT as usize;
    if value.len() > end {
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
    }
    Some(value)
}

/// Why recovery cancelled a message that was still queued: the runtime that
/// would have sent it is gone, and its exit belongs to the turn before.
pub(super) fn unsent() -> TurnTerminalOutcome {
    TurnTerminalOutcome {
        reason: TurnTerminalReason::Other,
        message: Some("harness process stopped before this message was sent".to_owned()),
        remediation: None,
        resets_at_ms: None,
    }
}

/// Records why recovery ended a turn whose runtime was lost. An error the
/// harness already reported as the turn's own failure stays its message:
/// an error item without a kind, so never a retried attempt or a notice. The
/// reason keeps a bounded copy, because the item can fall outside the newest
/// page of history that a reopened chat loads.
pub(super) fn record_recovered_in(
    transaction: &Transaction<'_>,
    owner: Owner<'_>,
    epoch: RuntimeEpoch,
    outcome: &TurnTerminalOutcome,
    now_millis: i64,
) -> Result<bool, StoreError> {
    let harness_error: Option<String> = transaction
        .maybe::<Option<String>>(
            "SELECT CASE WHEN json_type(payload_json,'$.payload.message')='text'
                         THEN json_extract(payload_json,'$.payload.message') END
             FROM items WHERE session_id=?1 AND runtime_epoch=?2 AND turn_id=?3
               AND kind='error'
               AND json_extract(payload_json,'$.payload.kind') IS NULL
             ORDER BY ordinal DESC LIMIT 1",
            params![owner.session, epoch.get() as i64, owner.turn],
        )?
        .flatten();
    let outcome = TurnTerminalOutcome {
        message: recordable_text(harness_error).or_else(|| outcome.message.clone()),
        ..outcome.clone()
    };
    record_in(transaction, owner, epoch, &outcome, now_millis)
}

fn bounded(value: Option<&str>, resource: &'static str) -> Result<(), StoreError> {
    if value.is_some_and(|value| value.is_empty() || value.len() as u64 > MESSAGE_LIMIT) {
        return Err(StoreError::Capacity {
            resource,
            limit: MESSAGE_LIMIT,
        });
    }
    Ok(())
}

pub(super) fn latest_kind(
    connection: &rusqlite::Connection,
    turn: &str,
    session: &str,
    runtime_epoch: i64,
) -> Result<Option<TurnTerminalReason>, StoreError> {
    let raw: Option<String> = connection.cached_maybe(
        "SELECT kind FROM acp_turn_terminal_reasons
         WHERE session_id=?1 AND turn_id=?2 AND runtime_epoch=?3
         ORDER BY created_at DESC LIMIT 1",
        params![session, turn, runtime_epoch],
    )?;
    Ok(raw.as_deref().map(stored_kind))
}

pub(super) fn latest_kinds_batch(
    connection: &rusqlite::Connection,
    keys: &[(&str, &str, i64)],
) -> Result<std::collections::HashMap<(String, String, i64), TurnTerminalReason>, StoreError> {
    if keys.is_empty() {
        return Ok(std::collections::HashMap::new());
    }
    let payload = serde_json::to_string(keys)
        .map_err(|_| StoreError::Corrupt("terminal reason batch key"))?;
    let mut stmt = connection.prepare_cached(
        "WITH requested(session_id, turn_id, runtime_epoch) AS (
           SELECT DISTINCT json_extract(value, '$[0]'),
                           json_extract(value, '$[1]'),
                           CAST(json_extract(value, '$[2]') AS INTEGER)
           FROM json_each(?1)
         )
         SELECT tr.session_id, tr.turn_id, tr.runtime_epoch, tr.kind
         FROM requested r
         JOIN acp_turn_terminal_reasons tr
           ON tr.session_id = r.session_id
          AND tr.runtime_epoch = r.runtime_epoch
          AND tr.turn_id = r.turn_id",
    )?;
    let mut rows = stmt.query([payload])?;
    let mut out = std::collections::HashMap::with_capacity(keys.len());
    while let Some(row) = rows.next()? {
        let session_id: String = row.get(0)?;
        let turn_id: String = row.get(1)?;
        let runtime_epoch: i64 = row.get(2)?;
        let kind: String = row.get(3)?;
        out.insert((session_id, turn_id, runtime_epoch), stored_kind(&kind));
    }
    Ok(out)
}

pub(super) fn stored_kind(kind: &str) -> TurnTerminalReason {
    TurnTerminalReason::parse(kind).unwrap_or(TurnTerminalReason::CancelledByUser)
}
