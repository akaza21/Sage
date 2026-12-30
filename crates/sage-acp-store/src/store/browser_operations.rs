use std::collections::HashSet;

use rusqlite::params;

use crate::projection::BrowserOperationProjection;

use super::{StoreError, item_rows::TurnRow, rows::Rows};

pub(crate) mod validation;
pub(crate) mod write;

/// The first terminal fact of one operation, sought by its start's sequence
/// through `idx_session_facts_operation_terminal`.
const TERMINAL_SQL: &str = "SELECT payload_json,payload_bytes,payload_digest FROM session_facts
     WHERE session_id=?1 AND kind='browserOperationTerminal'
     AND json_extract(payload_json,'$.s')=?2 ORDER BY sequence LIMIT 1";

pub(super) struct RawStartFact {
    pub(super) sequence: i64,
    pub(super) payload_json: String,
    pub(super) payload_bytes: i64,
    pub(super) payload_digest: String,
}

pub(super) fn decode_from_facts(
    connection: &rusqlite::Connection,
    turn: &TurnRow,
    starts: Vec<RawStartFact>,
    collapsed_payloads: &[String],
) -> Result<(Vec<BrowserOperationProjection>, u64), StoreError> {
    if starts.is_empty() && collapsed_payloads.is_empty() {
        return Ok((Vec::new(), 0));
    }
    let mut collapsed_seqs = HashSet::with_capacity(collapsed_payloads.len());
    let mut count = 0_u64;
    for payload in collapsed_payloads {
        let value: serde_json::Value = serde_json::from_str(payload)
            .map_err(|_| StoreError::Corrupt("browser collapsed fact"))?;
        if let Some(seq) = value.get("s").and_then(serde_json::Value::as_i64) {
            collapsed_seqs.insert(seq);
        }
        if let Some(n) = value.get("count").and_then(serde_json::Value::as_u64) {
            count = count.saturating_add(n);
        }
    }
    let active: Vec<RawStartFact> = starts
        .into_iter()
        .filter(|start| !collapsed_seqs.contains(&start.sequence))
        .collect();
    if active.len() > 32 {
        return Err(StoreError::Corrupt("browser operations per turn"));
    }
    let operations = active
        .into_iter()
        .map(|start| {
            let RawStartFact {
                sequence,
                payload_json: value,
                payload_bytes: bytes,
                payload_digest: digest,
            } = start;
            if bytes != value.len() as i64 || digest != super::facts::hex_digest(value.as_bytes()) {
                return Err(StoreError::Corrupt("browser operation fact integrity"));
            }
            let mut record = serde_json::from_str::<BrowserOperationProjection>(&value)
                .map_err(|_| StoreError::Corrupt("browser operation fact"))?;
            if record.project_id.as_str() != turn.project_id.as_str()
                || record.chat_id.as_str() != turn.chat_id.as_str()
                || record.session_id.as_str() != turn.session_id.as_str()
                || record.turn_id.as_str() != turn.id.as_str()
            {
                return Err(StoreError::Corrupt("browser operation owner"));
            }
            let terminal: Option<(String, i64, String)> =
                connection.cached_maybe(TERMINAL_SQL, params![turn.session_id, sequence])?;
            if let Some((payload, bytes, digest)) = terminal {
                if bytes != payload.len() as i64
                    || digest != super::facts::hex_digest(payload.as_bytes())
                {
                    return Err(StoreError::Corrupt("browser terminal fact integrity"));
                }
                let terminal: write::TerminalFact = serde_json::from_str(&payload)
                    .map_err(|_| StoreError::Corrupt("browser terminal fact"))?;
                if terminal.s != sequence
                    || terminal.t < record.created_at
                    || !matches!(
                        terminal.p.as_str(),
                        "completed" | "denied" | "failed" | "outcomeUnknown"
                    )
                    || terminal.r.len() > 512
                {
                    return Err(StoreError::Corrupt("browser terminal fact"));
                }
                record.phase = terminal.p;
                record.result_summary = Some(terminal.r);
                record.updated_at = terminal.t;
            }
            Ok(record)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok((operations, count))
}
