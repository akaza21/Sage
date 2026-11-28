use sage_acp_protocol::{
    contract::{RequiredText, SchemaVersionV1},
    intent::CapabilitySnapshotV1,
};

pub(super) fn capabilities(model_count: u16, config_count: u16) -> CapabilitySnapshotV1 {
    CapabilitySnapshotV1 {
        prompt_resources: true,
        prompt_images: true,
        schema_version: SchemaVersionV1,
        protocol_version: RequiredText::new(
            "protocolVersion",
            format!("pi-rpc-{}", crate::acp::bindings::pi::PI_VERSION),
        )
        .expect("fixed protocol version"),
        new_session: true,
        resume_session: true,
        load_session: false,
        close_session: false,
        prompt: true,
        cancel: true,
        rewind: sage_acp_protocol::intent::RewindCapability {
            targets: sage_acp_protocol::intent::RewindTargets::AnyUserMessage,
            fork_at: true,
            ..Default::default()
        },
        native_session_compact: true,
        native_session_import: false,
        native_review: false,
        native_background_terminals: false,
        background_task_output_read: false,
        goal: Default::default(),
        active_turn_steer: true,
        child_conversation_projection: false,
        child_transcript_read: false,
        permission_reject_reason: false,
        // Pi takes `set_model` between runs; Sage holds a pick until then.
        model_change_during_turn: true,
        collaboration_event_projection: false,
        multi_root_extension_schema_id: None,
        model_count,
        config_count,
    }
}
