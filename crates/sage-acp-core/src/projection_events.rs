use sage_acp_protocol::contract::{
    ProjectionRevision, SageAgentSessionId, SageChatId, SageProjectId,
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

fn is_zero_epoch(epoch: &u64) -> bool {
    *epoch == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildProjectionChangedV1 {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub session_id: SageAgentSessionId,
    pub child_projection_epoch: u64,
}
