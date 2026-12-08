use sage_acp_protocol::{
    contract::{
        ProjectGeneration, ProjectionRevision, RequiredText, RuntimeEpoch, SageAgentSessionId,
        SageChatId, SageProjectId, SchemaVersionV1,
    },
    intent::{CapabilitySnapshotV1, RewindCapability},
    scheduler::RuntimeOwner,
};

use crate::intent_validation::IntentSnapshot;

pub fn default_capabilities() -> CapabilitySnapshotV1 {
    CapabilitySnapshotV1 {
        schema_version: SchemaVersionV1,
        protocol_version: RequiredText::new("protocol", "1").unwrap(),
        new_session: true,
        resume_session: false,
        load_session: false,
        close_session: true,
        prompt: true,
        cancel: true,
        rewind: RewindCapability::latest_fork(false),
        native_session_compact: false,
        native_session_import: false,
        native_review: false,
        native_background_terminals: false,
        background_task_output_read: false,
        goal: Default::default(),
        active_turn_steer: false,
        child_conversation_projection: false,
        child_transcript_read: false,
        permission_reject_reason: false,
        model_change_during_turn: false,
        collaboration_event_projection: false,
        multi_root_extension_schema_id: None,
        model_count: 0,
        prompt_resources: false,
        prompt_images: false,
        config_count: 0,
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

pub fn test_owner(
    project_id: &str,
    chat_id: &str,
    session_id: &str,
    runtime_epoch: u64,
) -> RuntimeOwner {
    RuntimeOwner {
        project_id: SageProjectId::parse(project_id).expect("test project id"),
        chat_id: SageChatId::parse(chat_id).expect("test chat id"),
        session_id: SageAgentSessionId::parse(session_id).expect("test session id"),
        runtime_epoch: RuntimeEpoch::new(runtime_epoch).expect("test runtime epoch"),
    }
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
