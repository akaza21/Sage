use crate::ipc::IntentSnapshot;
use sage_acp_protocol::contract::{
    EntityRevision, ProjectGeneration, ProjectionRevision, RuntimeEpoch, SageAgentSessionId,
    SageChatId, SageProjectId, SageTurnId,
};
use sage_acp_store::store::{StoreError, parse_turn_state, service_queries};
use sage_db::database::Database;

pub(super) fn load_intent_snapshot(
    database: &Database,
    project_id: SageProjectId,
    project_generation: ProjectGeneration,
    chat_id: SageChatId,
) -> Result<IntentSnapshot, StoreError> {
    let row = service_queries::chat_intent_snapshot_row(
        &database.read_connection(),
        project_id.as_str(),
        chat_id.as_str(),
    )?
    .ok_or(StoreError::Conflict { resource: "chat" })?;
    Ok(IntentSnapshot {
        project_id,
        project_generation,
        chat_id,
        projection_revision: projection(row.0, "projection revision")?,
        intent_revision: projection(row.1, "intent revision")?,
        session_id: row
            .2
            .map(SageAgentSessionId::parse)
            .transpose()
            .map_err(|_| StoreError::Corrupt("session id"))?,
        runtime_epoch: row
            .3
            .map(|value| {
                RuntimeEpoch::new(checked(value, "runtime epoch")?)
                    .map_err(|_| StoreError::Corrupt("runtime epoch"))
            })
            .transpose()?,
        turn_id: row
            .4
            .map(SageTurnId::parse)
            .transpose()
            .map_err(|_| StoreError::Corrupt("turn id"))?,
        turn_state: row.5.as_deref().map(parse_turn_state).transpose()?,
        turn_revision: row
            .6
            .map(|value| {
                EntityRevision::new(checked(value, "turn revision")?)
                    .map_err(|_| StoreError::Corrupt("turn revision"))
            })
            .transpose()?,
    })
}

fn projection(value: i64, resource: &'static str) -> Result<ProjectionRevision, StoreError> {
    ProjectionRevision::new(checked(value, resource)?).map_err(|_| StoreError::Corrupt(resource))
}

fn checked(value: i64, resource: &'static str) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|_| StoreError::Corrupt(resource))
}
