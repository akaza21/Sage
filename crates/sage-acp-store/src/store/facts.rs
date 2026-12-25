use rusqlite::{OptionalExtension, Transaction, params};
use sage_acp_protocol::contract::{EntityRevision, ProjectionRevision};
use sage_core::limits::LIMITS;
use sha2::{Digest, Sha256};

use super::{
    FactPayload, StoreError, TurnMutationCommand,
    usage::{self, Growth},
};

pub(crate) fn append_fact(
    transaction: &Transaction<'_>,
    command: &TurnMutationCommand,
    kind: &'static str,
    state: &'static str,
    entity_id: &str,
    projection_revision: ProjectionRevision,
) -> Result<(), StoreError> {
    let payload = serde_json::to_string(&FactPayload {
        kind: kind.into(),
        entity_id: entity_id.into(),
        state: state.into(),
    })
    .map_err(|_| StoreError::Corrupt("fact serialization"))?;
    append_fact_payload(
        transaction,
        command.project_id.as_str(),
        command.chat_id.as_str(),
        command.session_id.as_str(),
        Some(command.turn_id.as_str()),
        kind,
        &payload,
        projection_revision,
        command.now_millis,
    )
}

#[expect(clippy::too_many_arguments, reason = "one input per fact column")]
pub fn append_fact_payload(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    turn_id: Option<&str>,
    kind: &str,
    payload: &str,
    projection_revision: ProjectionRevision,
    now_millis: i64,
) -> Result<(), StoreError> {
    let payload_bytes = i64::try_from(payload.len()).map_err(|_| StoreError::PayloadTooLarge)?;
    if payload_bytes > LIMITS.durable.fact_bytes_each as i64 {
        return Err(StoreError::PayloadTooLarge);
    }
    let growth = Growth::facts(1, payload_bytes);
    usage::ensure_capacity(transaction, session_id, growth)?;
    let sequence: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(sequence),0)+1 FROM session_facts WHERE session_id=?1",
        [session_id],
        |row| row.get(0),
    )?;
    if sequence <= 0 {
        return Err(StoreError::CounterExhausted);
    }
    transaction.execute(
        "INSERT INTO session_facts (project_id,chat_id,session_id,sequence,turn_id,kind,
         payload_json,payload_bytes,payload_digest,projection_revision,created_at)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
        params![
            project_id,
            chat_id,
            session_id,
            sequence,
            turn_id,
            kind,
            payload,
            payload_bytes,
            hex_digest(payload.as_bytes()),
            projection_revision.get() as i64,
            now_millis
        ],
    )?;
    usage::record(transaction, session_id, growth)
}

pub(crate) fn next_projection_revision(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
) -> Result<ProjectionRevision, StoreError> {
    let current: i64 = transaction
        .query_row(
            "SELECT projection_revision FROM chats WHERE project_id=?1 AND id=?2",
            params![project_id, chat_id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::Conflict { resource: "chat" })?;
    projection_from_i64(current)?
        .next()
        .map_err(|_| StoreError::CounterExhausted)
}

pub(crate) fn publish_projection(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    revision: ProjectionRevision,
    now_millis: i64,
) -> Result<(), StoreError> {
    ensure_one(transaction.execute(
        "UPDATE chats SET projection_revision=?3,updated_at=?4 WHERE project_id=?1 AND id=?2 AND projection_revision<?3",
        params![project_id,chat_id,revision.get() as i64,now_millis],
    )?,"chat projection")?;
    super::workspace_settle::settle_terminal(transaction, session_id)?;
    ensure_one(transaction.execute(
        "UPDATE agent_sessions SET projection_revision=?2 WHERE id=?1 AND projection_revision<?2",
        params![session_id,revision.get() as i64],
    )?,"session projection")
}

pub(crate) fn publish_send_neutral_projection(
    transaction: &Transaction<'_>,
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    revision: ProjectionRevision,
    _now_millis: i64,
) -> Result<(), StoreError> {
    let intent: i64 = transaction.query_row(
        "SELECT intent_revision FROM chats WHERE project_id=?1 AND id=?2",
        params![project_id, chat_id],
        |row| row.get(0),
    )?;
    ensure_one(
        transaction.execute(
            "UPDATE chats SET projection_revision=?3 WHERE project_id=?1 AND id=?2 AND projection_revision<?3",
            params![project_id, chat_id, revision.get() as i64],
        )?,
        "chat projection",
    )?;
    super::workspace_settle::settle_terminal(transaction, session_id)?;
    ensure_one(
        transaction.execute(
            "UPDATE agent_sessions SET projection_revision=?2 WHERE id=?1 AND projection_revision<?2",
            params![session_id, revision.get() as i64],
        )?,
        "session projection",
    )?;
    ensure_one(
        transaction.execute(
            "UPDATE chats SET intent_revision=?3 WHERE project_id=?1 AND id=?2",
            params![project_id, chat_id, intent],
        )?,
        "chat intent",
    )
}

pub(crate) fn check_add(
    current: i64,
    added: i64,
    limit: u64,
    resource: &'static str,
) -> Result<(), StoreError> {
    if current < 0
        || added < 0
        || current
            .checked_add(added)
            .is_none_or(|next| next > limit as i64)
    {
        Err(StoreError::Capacity { resource, limit })
    } else {
        Ok(())
    }
}

pub(crate) fn entity_revision_from_i64(value: i64) -> Result<EntityRevision, StoreError> {
    EntityRevision::new(u64::try_from(value).map_err(|_| StoreError::Corrupt("entity revision"))?)
        .map_err(|_| StoreError::Corrupt("entity revision"))
}

pub(crate) fn projection_from_i64(value: i64) -> Result<ProjectionRevision, StoreError> {
    ProjectionRevision::new(
        u64::try_from(value).map_err(|_| StoreError::Corrupt("projection revision"))?,
    )
    .map_err(|_| StoreError::Corrupt("projection revision"))
}

pub fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

pub(crate) fn ensure_one(changed: usize, resource: &'static str) -> Result<(), StoreError> {
    if changed == 1 {
        Ok(())
    } else {
        Err(StoreError::Corrupt(resource))
    }
}

pub(crate) fn commit(transaction: Transaction<'_>) -> Result<(), StoreError> {
    transaction.commit().map_err(|_| StoreError::CommitUnknown)
}
