use sage_acp_core::IntentSnapshot;
use sage_acp_protocol::contract::{
    ContractError, ProjectGeneration, ProjectionRevision, RuntimeEpoch, SageAgentSessionId,
    SageChatId, SageProjectId, SageTurnId,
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
    let runtime_epoch = |value| counter(value, "runtime epoch", RuntimeEpoch::new);
    Ok(IntentSnapshot {
        project_id,
        project_generation,
        chat_id,
        projection_revision: counter(row.0, "projection revision", ProjectionRevision::new)?,
        intent_revision: counter(row.1, "intent revision", ProjectionRevision::new)?,
        session_id: row
            .2
            .map(SageAgentSessionId::parse)
            .transpose()
            .map_err(|_| StoreError::Corrupt("session id"))?,
        runtime_epoch: row.3.map(runtime_epoch).transpose()?,
        turn_id: row
            .4
            .map(SageTurnId::parse)
            .transpose()
            .map_err(|_| StoreError::Corrupt("turn id"))?,
    })
}

fn counter<T>(
    value: i64,
    resource: &'static str,
    new: fn(u64) -> Result<T, ContractError>,
) -> Result<T, StoreError> {
    let value = u64::try_from(value).ok();
    value
        .and_then(|value| new(value).ok())
        .ok_or(StoreError::Corrupt(resource))
}
