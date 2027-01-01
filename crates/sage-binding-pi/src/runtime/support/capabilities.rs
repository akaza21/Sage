use sage_acp_protocol::{contract::RequiredText, intent::CapabilitySnapshotV1};

pub(super) fn capabilities(model_count: u16, config_count: u16) -> CapabilitySnapshotV1 {
    CapabilitySnapshotV1 {
        prompt_resources: true,
        prompt_images: true,
        resume_session: true,
        rewind: sage_acp_protocol::intent::RewindCapability {
            effects: sage_acp_protocol::intent::RewindEffects {
                conversation: true,
                files: false,
                file_preview: false,
            },
            targets: sage_acp_protocol::intent::RewindTargets::AnyUserMessage,
            fork_at: true,
            on_resume: false,
            runtime_checkpoint: false,
            fork_latest: false,
            fork_rebind: true,
        },
        native_session_compact: true,
        active_turn_steer: true,
        model_change_during_turn: true,
        model_count,
        config_count,
        ..CapabilitySnapshotV1::new(
            RequiredText::new("protocolVersion", format!("pi-rpc-{}", crate::PI_VERSION))
                .expect("fixed protocol version"),
        )
    }
}
