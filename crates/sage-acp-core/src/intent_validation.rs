use sage_acp_protocol::contract::{
    ProjectGeneration, ProjectionRevision, RuntimeEpoch, SageAgentSessionId, SageChatId,
    SageProjectId, SageTurnId, admits_projection,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntentSnapshot {
    pub project_id: SageProjectId,
    pub project_generation: ProjectGeneration,
    pub chat_id: SageChatId,
    pub projection_revision: ProjectionRevision,
    pub intent_revision: ProjectionRevision,
    pub session_id: Option<SageAgentSessionId>,
    pub runtime_epoch: Option<RuntimeEpoch>,
    pub turn_id: Option<SageTurnId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum IntentError {
    #[error("intent belongs to a different project")]
    ForeignProject,
    #[error("project generation is stale")]
    StaleProjectGeneration,
    #[error("intent belongs to a different chat")]
    ForeignChat,
    #[error("projection revision is stale")]
    StaleProjectionRevision,
}

pub fn validate_base_intent(
    project_id: &SageProjectId,
    project_generation: ProjectGeneration,
    chat_id: &SageChatId,
    expected_projection_revision: ProjectionRevision,
    snapshot: &IntentSnapshot,
) -> Result<(), IntentError> {
    if project_id != &snapshot.project_id {
        return Err(IntentError::ForeignProject);
    }
    if project_generation != snapshot.project_generation {
        return Err(IntentError::StaleProjectGeneration);
    }
    if chat_id != &snapshot.chat_id {
        return Err(IntentError::ForeignChat);
    }
    if !admits_projection(
        snapshot.intent_revision,
        snapshot.projection_revision,
        expected_projection_revision,
    ) {
        return Err(IntentError::StaleProjectionRevision);
    }
    Ok(())
}
