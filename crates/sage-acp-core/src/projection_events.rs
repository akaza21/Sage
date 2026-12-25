use sage_acp_protocol::{
    contract::{ProjectionRevision, SageAgentSessionId, SageChatId, SageProjectId},
    scheduler::RuntimeOwner,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectionChangedV1 {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub projection_revision: ProjectionRevision,
    #[serde(default, skip_serializing_if = "is_zero_epoch")]
    pub child_projection_epoch: u64,
}

impl ProjectionChangedV1 {
    pub fn for_owner(owner: &RuntimeOwner, projection_revision: ProjectionRevision) -> Self {
        Self {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            projection_revision,
            child_projection_epoch: 0,
        }
    }
}

fn is_zero_epoch(epoch: &u64) -> bool {
    *epoch == 0
}
