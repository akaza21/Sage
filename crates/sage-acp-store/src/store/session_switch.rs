//! Atomically replaces an idle Chat's head session when the user switches
//! harness or model mid-chat, preserving all prior sessions and turns in the
//! same Chat transcript and recording a `sessionHarnessSwitch` fact when
//! changing harnesses so Turn 1 can carry a bounded, redacted context summary.

use rusqlite::{OptionalExtension, params};
use sage_db::database::Database;

use sage_acp_protocol::{
    contract::{EntityRevision, SageAgentSessionId},
    lifecycle::SessionState,
};

use super::{
    MutationDisposition, StoreError,
    facts::{append_fact_payload, entity_revision_from_i64, next_projection_revision},
    session_head::{HeadSession, install_head_session, resumable_conversation},
    sessions::{
        PENDING_CAPABILITIES_JSON, SessionMutation, StartSessionCommand, append_intent_fact,
        ensure_one, ensure_session_capacity, update_chat, validate_chat_revision, validate_start,
    },
    terminal::append_entity_fact,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceSessionHeadCommand {
    pub start: StartSessionCommand,
    pub carry_context: bool,
}

/// Closes any idle head session on the Chat and installs the new session in one
/// transaction. Refuses if the current head has a non-terminal turn or an active
/// runtime epoch (`starting`, `running`, or `terminating`).
pub fn replace_session_head(
    database: &Database,
    command: ReplaceSessionHeadCommand,
) -> Result<SessionMutation, StoreError> {
    let start = command.start;
    validate_start(&start)?;
    let mut connection = database
        .write_connection()
        .map_err(|_| StoreError::Conflict {
            resource: "session",
        })?;
    let transaction = connection.transaction()?;
    if let Some(duplicate) = super::session_duplicates::start_duplicate(&transaction, &start)? {
        return Ok(duplicate);
    }
    validate_chat_revision(
        &transaction,
        &start.project_id,
        &start.chat_id,
        start.expected_projection_revision,
    )?;
    ensure_session_capacity(&transaction, &start.project_id, &start.chat_id)?;

    let existing: Option<(String, String, Option<String>, String, i64)> = transaction
        .query_row(
            "SELECT s.id,s.binding_id,s.model_id,s.state,s.revision
             FROM chat_session_heads h
             JOIN agent_sessions s ON s.id=h.session_id
             WHERE h.project_id=?1 AND h.chat_id=?2",
            params![start.project_id.as_str(), start.chat_id.as_str()],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;

    let projection = next_projection_revision(
        &transaction,
        start.project_id.as_str(),
        start.chat_id.as_str(),
    )?;

    let mut previous_harness: Option<(SageAgentSessionId, String, Option<String>)> = None;
    if let Some((old_id, old_binding, old_model, old_state, old_revision)) = existing {
        let active_turn: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE session_id=?1
               AND state NOT IN ('completed','interrupted','cancelled','failed','deliveryUnknown'))",
            [old_id.as_str()],
            |row| row.get(0),
        )?;
        if active_turn {
            return Err(StoreError::Conflict {
                resource: "activeTurn",
            });
        }
        let active_epoch: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_runtime_epochs WHERE session_id=?1
               AND state IN ('starting','running','terminating'))",
            [old_id.as_str()],
            |row| row.get(0),
        )?;
        if active_epoch {
            return Err(StoreError::Conflict {
                resource: "runtimeEpoch",
            });
        }
        let old_session_id = SageAgentSessionId::parse(old_id)
            .map_err(|_| StoreError::Corrupt("head session id"))?;
        ensure_one(
            transaction.execute(
                "DELETE FROM chat_session_heads WHERE session_id=?1",
                [old_session_id.as_str()],
            )?,
            "chat head",
        )?;
        if matches!(old_state.as_str(), "created" | "ready" | "closing") {
            let next_rev = entity_revision_from_i64(old_revision)?
                .next()
                .map_err(|_| StoreError::CounterExhausted)?;
            if old_state != "closing" {
                ensure_one(
                    transaction.execute(
                        "UPDATE agent_sessions SET state='closing',residency='cold' WHERE id=?1 AND state IN ('created','ready')",
                        [old_session_id.as_str()],
                    )?,
                    "session",
                )?;
            }
            ensure_one(
                transaction.execute(
                    "UPDATE agent_sessions SET state='closed',residency='cold',revision=?2,
                     projection_revision=?3,updated_at=?4,terminal_at=?4
                     WHERE id=?1 AND state='closing'",
                    params![
                        old_session_id.as_str(),
                        next_rev.get() as i64,
                        projection.get() as i64,
                        start.now_millis
                    ],
                )?,
                "session",
            )?;
            append_entity_fact(
                &transaction,
                &start.project_id,
                &start.chat_id,
                &old_session_id,
                None,
                "sessionTerminal",
                old_session_id.as_str(),
                "closed",
                projection,
                start.now_millis,
            )?;
        }
        previous_harness = Some((old_session_id, old_binding, old_model));
    }

    let ordinal: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(ordinal),-1)+1 FROM agent_sessions WHERE chat_id=?1",
        [start.chat_id.as_str()],
        |row| row.get(0),
    )?;
    if ordinal < 0 {
        return Err(StoreError::CounterExhausted);
    }

    let returns_to_agent = previous_harness
        .as_ref()
        .is_some_and(|(_, binding, _)| binding != start.binding_id.as_str());
    let resumed = if returns_to_agent {
        resumable_conversation(
            &transaction,
            start.project_id.as_str(),
            start.chat_id.as_str(),
            start.binding_id.as_str(),
            ordinal,
        )?
    } else {
        None
    };
    let session_id = install_head_session(
        &transaction,
        HeadSession {
            project: start.project_id.as_str(),
            chat: start.chat_id.as_str(),
            ordinal,
            binding_id: start.binding_id.as_str(),
            binding_digest: &start.binding_digest,
            harness_version: start.harness_version.as_ref().map(|v| v.as_str()),
            model_id: start.model_id.as_ref().map(|v| v.as_str()),
            external_session_id: None,
            resumes_session_id: resumed.as_deref(),
            capabilities_json: PENDING_CAPABILITIES_JSON,
            state: "created",
        },
        projection,
        start.now_millis,
    )?;

    if let Some((prev_id, prev_binding, prev_model)) = &previous_harness {
        if prev_binding == start.binding_id.as_str()
            && prev_model.as_deref() == start.model_id.as_ref().map(|m| m.as_str())
        {
            crate::session_config::choices::copy(&transaction, prev_id, &session_id)?;
        } else if prev_binding != start.binding_id.as_str() {
            let payload = serde_json::json!({
                "kind": "sessionHarnessSwitch",
                "entityId": session_id.as_str(),
                "state": "committed",
                "previousSessionId": prev_id.as_str(),
                "previousBindingId": prev_binding,
                "carryContext": command.carry_context,
            })
            .to_string();
            append_fact_payload(
                &transaction,
                start.project_id.as_str(),
                start.chat_id.as_str(),
                session_id.as_str(),
                None,
                "sessionHarnessSwitch",
                &payload,
                projection,
                start.now_millis,
            )?;
        }
    }

    append_intent_fact(
        &transaction,
        &start.project_id,
        &start.chat_id,
        &session_id,
        None,
        "sessionStartIntent",
        &start.client_intent_id,
        projection,
        start.now_millis,
    )?;
    update_chat(
        &transaction,
        &start.project_id,
        &start.chat_id,
        projection,
        start.now_millis,
    )?;
    transaction
        .commit()
        .map_err(|_| StoreError::CommitUnknown)?;
    Ok(SessionMutation {
        session_id,
        runtime_epoch: None,
        state: SessionState::Created,
        revision: EntityRevision::ZERO,
        projection_revision: projection,
        disposition: MutationDisposition::Applied,
    })
}
