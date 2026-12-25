use rusqlite::Transaction;

use sage_acp_protocol::contract::{EntityRevision, ProjectionRevision};

use super::TurnMutationCommand;
use super::{
    EntityMutation, FactPayload, MutationDisposition, StoreError,
    facts::{append_fact_payload, entity_revision_from_i64, projection_from_i64},
};

pub fn apply_turn_terminal(
    connection: &mut rusqlite::Connection,
    command: TurnMutationCommand,
    terminal: sage_acp_protocol::lifecycle::TurnState,
    delivery: sage_acp_protocol::lifecycle::DeliveryState,
) -> Result<EntityMutation, StoreError> {
    super::send::transition_turn(connection, command, terminal, delivery, "turnTerminal").map(
        |value| EntityMutation {
            revision: value.revision,
            projection_revision: value.projection_revision,
            disposition: value.disposition,
        },
    )
}

#[expect(clippy::too_many_arguments, reason = "one input per fact column")]
pub(super) fn append_entity_fact(
    transaction: &Transaction<'_>,
    project: &sage_acp_protocol::contract::SageProjectId,
    chat: &sage_acp_protocol::contract::SageChatId,
    session: &sage_acp_protocol::contract::SageAgentSessionId,
    turn: Option<&sage_acp_protocol::contract::SageTurnId>,
    kind: &'static str,
    entity: &str,
    state: &'static str,
    projection: ProjectionRevision,
    now: i64,
) -> Result<(), StoreError> {
    let payload = serde_json::to_string(&FactPayload {
        kind: kind.into(),
        entity_id: entity.into(),
        state: state.into(),
    })
    .map_err(|_| StoreError::Corrupt("fact serialization"))?;
    append_fact_payload(
        transaction,
        project.as_str(),
        chat.as_str(),
        session.as_str(),
        turn.map(|value| value.as_str()),
        kind,
        &payload,
        projection,
        now,
    )
}

pub(super) fn duplicate(
    transaction: &Transaction<'_>,
    session: &str,
    revision: i64,
) -> Result<EntityMutation, StoreError> {
    let projection: i64 = transaction.query_row(
        "SELECT projection_revision FROM agent_sessions WHERE id=?1",
        [session],
        |row| row.get(0),
    )?;
    Ok(EntityMutation {
        revision: entity_revision_from_i64(revision)?,
        projection_revision: projection_from_i64(projection)?,
        disposition: MutationDisposition::Duplicate,
    })
}
pub(super) fn applied(
    revision: EntityRevision,
    projection_revision: ProjectionRevision,
) -> EntityMutation {
    EntityMutation {
        revision,
        projection_revision,
        disposition: MutationDisposition::Applied,
    }
}
pub(super) fn ensure_one(changed: usize, resource: &'static str) -> Result<(), StoreError> {
    if changed == 1 {
        Ok(())
    } else {
        Err(StoreError::Corrupt(resource))
    }
}
