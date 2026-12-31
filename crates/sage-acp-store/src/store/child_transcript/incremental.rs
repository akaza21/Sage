use std::collections::HashMap;

use rusqlite::{Connection, Transaction, params};
use sage_acp_protocol::{
    codex_protocol::{ChildItem, ChildTextRole, ChildTranscriptSnapshot, ChildTurn},
    intent::NormalizedPayload,
    lifecycle::{ItemLifecycle, ToolState},
};

use super::{ChildTranscriptScope, ChildTranscriptStoreError};
use crate::store::rows::Rows;

#[derive(Debug, Clone, Copy)]
pub(super) struct ChildMeta {
    pub retention_limited: bool,
    pub turn_count: usize,
    pub item_count: usize,
    pub next_sequence: u64,
    pub logical_bytes: usize,
}

pub(super) fn role_to_str(role: Option<ChildTextRole>) -> Option<&'static str> {
    match role {
        Some(ChildTextRole::User) => Some("user"),
        Some(ChildTextRole::Assistant) => Some("assistant"),
        None => None,
    }
}

fn parse_role(raw: Option<String>) -> Result<Option<ChildTextRole>, ChildTranscriptStoreError> {
    match raw.as_deref() {
        None => Ok(None),
        Some("user") => Ok(Some(ChildTextRole::User)),
        Some("assistant") => Ok(Some(ChildTextRole::Assistant)),
        Some(_) => Err(ChildTranscriptStoreError::Corrupt),
    }
}

pub(super) fn stub_json(
    child_thread_id: &str,
    parent_thread_id: &str,
    retention_limited: bool,
) -> Result<String, ChildTranscriptStoreError> {
    let stub = ChildTranscriptSnapshot {
        child_thread_id: child_thread_id.to_owned(),
        parent_thread_id: parent_thread_id.to_owned(),
        turns: Vec::new(),
        retention_limited,
    };
    serde_json::to_string(&stub).map_err(|_| ChildTranscriptStoreError::Corrupt)
}

pub(super) fn load_normalized(
    connection: &Connection,
    child_thread_id: &str,
    parent_thread_id: &str,
) -> Result<Option<ChildTranscriptSnapshot>, ChildTranscriptStoreError> {
    let Some(retention_limited): Option<bool> = connection.cached_maybe(
        "SELECT retention_limited FROM acp_child_thread_meta WHERE native_child_thread_id=?1",
        [child_thread_id],
    )?
    else {
        return Ok(None);
    };
    let turn_rows: Vec<(String, String)> = connection.cached_rows(
        "SELECT turn_id, status FROM acp_child_thread_turns
         WHERE native_child_thread_id=?1 ORDER BY turn_ordinal ASC",
        [child_thread_id],
    )?;
    let mut turns = Vec::with_capacity(turn_rows.len());
    let mut turn_pos = HashMap::with_capacity(turn_rows.len());
    for (idx, (id, status)) in turn_rows.into_iter().enumerate() {
        turn_pos.insert(id.clone(), idx);
        turns.push(ChildTurn {
            id,
            status,
            items: Vec::new(),
        });
    }
    let mut stmt = connection.prepare_cached(
        "SELECT turn_id, item_id, role, observed_sequence, lifecycle, tool_state, payload_json
         FROM acp_child_thread_items
         WHERE native_child_thread_id=?1
         ORDER BY turn_id, item_ordinal ASC",
    )?;
    let mut rows = stmt.query([child_thread_id])?;
    while let Some(row) = rows.next()? {
        let turn_id: String = row.get(0)?;
        let Some(&idx) = turn_pos.get(&turn_id) else {
            return Err(ChildTranscriptStoreError::Corrupt);
        };
        let item = decode_item_row(
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
            row.get(5)?,
            row.get(6)?,
        )?;
        turns[idx].items.push(item);
    }
    Ok(Some(ChildTranscriptSnapshot {
        child_thread_id: child_thread_id.to_owned(),
        parent_thread_id: parent_thread_id.to_owned(),
        turns,
        retention_limited,
    }))
}

fn decode_item_row(
    id: String,
    role: Option<String>,
    observed_sequence: Option<i64>,
    lifecycle: String,
    tool_state: Option<String>,
    payload_json: String,
) -> Result<ChildItem, ChildTranscriptStoreError> {
    let observed_sequence = observed_sequence
        .map(|seq| u64::try_from(seq).map_err(|_| ChildTranscriptStoreError::Corrupt))
        .transpose()?;
    let lifecycle = ItemLifecycle::parse(&lifecycle).ok_or(ChildTranscriptStoreError::Corrupt)?;
    let tool_state = tool_state
        .as_deref()
        .map(|raw| ToolState::parse(raw).ok_or(ChildTranscriptStoreError::Corrupt))
        .transpose()?;
    let payload: NormalizedPayload =
        serde_json::from_str(&payload_json).map_err(|_| ChildTranscriptStoreError::Corrupt)?;
    Ok(ChildItem {
        id,
        role: parse_role(role)?,
        observed_sequence,
        lifecycle,
        tool_state,
        payload,
    })
}

pub(super) fn load_turn_skeleton(
    connection: &Connection,
    scope: &ChildTranscriptScope,
    retention_limited: bool,
) -> Result<ChildTranscriptSnapshot, ChildTranscriptStoreError> {
    let rows: Vec<(String, String)> = connection.cached_rows(
        "SELECT turn_id, status FROM acp_child_thread_turns
         WHERE native_child_thread_id=?1 ORDER BY turn_ordinal ASC",
        [scope.child_thread_id.as_str()],
    )?;
    let turns = rows
        .into_iter()
        .map(|(id, status)| ChildTurn {
            id,
            status,
            items: Vec::new(),
        })
        .collect();
    Ok(ChildTranscriptSnapshot {
        child_thread_id: scope.child_thread_id.clone(),
        parent_thread_id: scope.parent_thread_id.clone(),
        turns,
        retention_limited,
    })
}

pub(super) fn turn_info(
    transaction: &Transaction<'_>,
    child_thread_id: &str,
    turn_id: &str,
) -> Result<Option<(i64, String, usize)>, ChildTranscriptStoreError> {
    let row: Option<(i64, String, i64)> = transaction.cached_maybe(
        "SELECT turn_ordinal, status, item_count FROM acp_child_thread_turns
         WHERE native_child_thread_id=?1 AND turn_id=?2",
        params![child_thread_id, turn_id],
    )?;
    row.map(|(ord, status, count)| {
        let count = usize::try_from(count).map_err(|_| ChildTranscriptStoreError::Corrupt)?;
        Ok((ord, status, count))
    })
    .transpose()
}

pub(super) fn load_item(
    transaction: &Transaction<'_>,
    child_thread_id: &str,
    turn_id: &str,
    item_id: &str,
) -> Result<Option<(ChildItem, usize)>, ChildTranscriptStoreError> {
    type Row = (
        Option<String>,
        Option<i64>,
        String,
        Option<String>,
        String,
        i64,
    );
    let row: Option<Row> = transaction.cached_maybe(
        "SELECT role, observed_sequence, lifecycle, tool_state, payload_json, encoded_bytes
         FROM acp_child_thread_items
         WHERE native_child_thread_id=?1 AND turn_id=?2 AND item_id=?3",
        params![child_thread_id, turn_id, item_id],
    )?;
    row.map(|(role, seq, lifecycle, tool_state, payload_json, bytes)| {
        let item = decode_item_row(
            item_id.to_owned(),
            role,
            seq,
            lifecycle,
            tool_state,
            payload_json,
        )?;
        let bytes = usize::try_from(bytes).map_err(|_| ChildTranscriptStoreError::Corrupt)?;
        Ok((item, bytes))
    })
    .transpose()
}

pub(super) fn has_item_anywhere(
    transaction: &Transaction<'_>,
    child_thread_id: &str,
    item_id: &str,
) -> Result<bool, rusqlite::Error> {
    transaction.one(
        "SELECT EXISTS(SELECT 1 FROM acp_child_thread_items
         WHERE native_child_thread_id=?1 AND item_id=?2)",
        params![child_thread_id, item_id],
    )
}
