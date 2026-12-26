use sage_acp_core::IntentSnapshot;
use sage_acp_protocol::contract::{
    ProjectGeneration, ProjectionRevision, RuntimeEpoch, SageAgentSessionId, SageChatId,
    SageProjectId, SageTurnId,
};
use sage_acp_store::{StoreError, chat_intent_snapshot_row};
use sage_db::database::Database;

pub(super) fn load_intent_snapshot(
    database: &Database,
    project_id: SageProjectId,
    project_generation: ProjectGeneration,
    chat_id: SageChatId,
) -> Result<IntentSnapshot, StoreError> {
    let row = chat_intent_snapshot_row(database, project_id.as_str(), chat_id.as_str())?
        .ok_or(StoreError::Conflict("chat"))?;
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
    })
}

fn projection(value: i64, resource: &'static str) -> Result<ProjectionRevision, StoreError> {
    ProjectionRevision::new(checked(value, resource)?).map_err(|_| StoreError::Corrupt(resource))
}

fn checked(value: i64, resource: &'static str) -> Result<u64, StoreError> {
    u64::try_from(value).map_err(|_| StoreError::Corrupt(resource))
}
