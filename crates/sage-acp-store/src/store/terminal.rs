use rusqlite::Transaction;

use sage_acp_protocol::contract::{EntityRevision, ProjectionRevision};

use super::TurnMutationCommand;
use super::{
    EntityMutation, MutationDisposition, StoreError,
    facts::{entity_revision_from_i64, session_projection},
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

pub(super) fn duplicate(
    transaction: &Transaction<'_>,
    session: &str,
    revision: i64,
) -> Result<EntityMutation, StoreError> {
    Ok(EntityMutation {
        revision: entity_revision_from_i64(revision)?,
        projection_revision: session_projection(transaction, session)?,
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
