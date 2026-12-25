use sage_acp_protocol::{
    contract::{ProjectGeneration, ProjectionRevision, RequiredText},
    intent::{CapabilitySnapshotV1, RewindCapability},
    scheduler::RuntimeOwner,
};

use crate::intent_validation::IntentSnapshot;

pub fn default_capabilities() -> CapabilitySnapshotV1 {
    CapabilitySnapshotV1 {
        close_session: true,
        rewind: RewindCapability::latest_fork(false),
        ..CapabilitySnapshotV1::new(RequiredText::new("protocol", "1").unwrap())
    }
}

pub fn capabilities_with(edit: impl FnOnce(&mut CapabilitySnapshotV1)) -> CapabilitySnapshotV1 {
    let mut capabilities = default_capabilities();
    edit(&mut capabilities);
    capabilities
}

pub fn capabilities_json_with(edit: impl FnOnce(&mut CapabilitySnapshotV1)) -> String {
    serde_json::to_string(&capabilities_with(edit)).expect("serialize test capabilities")
}

pub fn idle_intent_snapshot(
    owner: &RuntimeOwner,
    projection_revision: ProjectionRevision,
) -> IntentSnapshot {
    IntentSnapshot {
        project_id: owner.project_id.clone(),
        project_generation: ProjectGeneration::ZERO,
        chat_id: owner.chat_id.clone(),
        projection_revision,
        intent_revision: projection_revision,
        session_id: Some(owner.session_id.clone()),
        runtime_epoch: Some(owner.runtime_epoch),
        turn_id: None,
        turn_state: None,
        turn_revision: None,
    }
}
