use crate::projection::ActivityRole;
use sage_acp_protocol::{
    contract::RequiredText,
    intent::{ActivityProvenanceV1, ExternalId, NormalizedPayload},
    lifecycle::{ActivityLifecycle, ItemLifecycle, ToolState},
};

use super::TurnScope;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DurableActivityItem {
    pub scope: TurnScope,
    pub external_activity_id: ExternalId,
    pub external_item_id: ExternalId,
    pub parent_external_activity_id: Option<ExternalId>,
    pub parent_external_item_id: ExternalId,
    pub activity_kind: RequiredText<128>,
    pub role: ActivityRole,
    pub activity_lifecycle: ActivityLifecycle,
    pub depth: u8,
    pub observed_sequence: u64,
    pub provenance: ActivityProvenanceV1,
    pub item_lifecycle: ItemLifecycle,
    pub item_tool_state: Option<ToolState>,
    pub payload: NormalizedPayload,
    pub payload_digest: String,
    pub now_millis: i64,
}
