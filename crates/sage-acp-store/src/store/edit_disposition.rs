//! Durable persistence for agent edit dispositions on turn snapshots.

use rusqlite::{OptionalExtension, params};
use sage_db::database::Database;

use sage_acp_protocol::contract::{
    EntityRevision, SageAgentSessionId, SageChatId, SageProjectId, SageTurnId,
};

use super::{StoreError, facts};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentEditDisposition {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub turn_id: SageTurnId,
    pub expected_revision: EntityRevision,
    pub state: AgentEditDispositionState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentEditDispositionState {
    Accepted,
    Rejected,
}

pub fn record_agent_edit_disposition_in(
    database: &Database,
    disposition: &AgentEditDisposition,
    now_millis: i64,
) -> Result<(), StoreError> {
    let mut connection = database.connection();
    let transaction = connection.transaction()?;
    let revision: i64 = transaction
        .query_row(
            "SELECT turns.revision FROM turns
             INNER JOIN agent_sessions ON agent_sessions.id=turns.session_id
             WHERE turns.project_id=?1 AND turns.chat_id=?2 AND turns.session_id=?3
               AND turns.id=?4 AND agent_sessions.project_id=?1 AND agent_sessions.chat_id=?2",
            params![
                disposition.project_id.as_str(),
                disposition.chat_id.as_str(),
                disposition.session_id.as_str(),
                disposition.turn_id.as_str(),
            ],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::Conflict { resource: "turn" })?;
    if facts::entity_revision_from_i64(revision)? != disposition.expected_revision {
        return Err(StoreError::Conflict {
            resource: "turnRevision",
        });
    }
    let existing: i64 = transaction.query_row(
        "SELECT COUNT(*) FROM session_facts
         WHERE project_id=?1 AND chat_id=?2 AND session_id=?3 AND turn_id=?4
           AND kind='agentEditDisposition'",
        params![
            disposition.project_id.as_str(),
            disposition.chat_id.as_str(),
            disposition.session_id.as_str(),
            disposition.turn_id.as_str(),
        ],
        |row| row.get(0),
    )?;
    if existing != 0 {
        return Err(StoreError::Conflict {
            resource: "agentEditDisposition",
        });
    }
    let projection_revision = facts::next_projection_revision(
        &transaction,
        disposition.project_id.as_str(),
        disposition.chat_id.as_str(),
    )?;
    let payload = serde_json::to_string(&serde_json::json!({
        "kind": "agentEditDisposition",
        "entityId": disposition.turn_id.as_str(),
        "state": match disposition.state {
            AgentEditDispositionState::Accepted => "accepted",
            AgentEditDispositionState::Rejected => "rejected",
        },
        "expectedRevision": disposition.expected_revision.get().to_string(),
    }))
    .map_err(|_| StoreError::Corrupt("agent edit disposition serialization"))?;
    facts::append_fact_payload(
        &transaction,
        disposition.project_id.as_str(),
        disposition.chat_id.as_str(),
        disposition.session_id.as_str(),
        Some(disposition.turn_id.as_str()),
        "agentEditDisposition",
        &payload,
        projection_revision,
        now_millis,
    )?;
    facts::publish_projection(
        &transaction,
        disposition.project_id.as_str(),
        disposition.chat_id.as_str(),
        disposition.session_id.as_str(),
        projection_revision,
        now_millis,
    )?;
    transaction.commit().map_err(|_| StoreError::CommitUnknown)
}
