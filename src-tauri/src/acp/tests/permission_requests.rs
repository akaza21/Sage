use crate::acp::store::history_sessions::permission_requests_supported;
use sage_acp_protocol::intent::{BindingId, CapabilitySnapshotV1};

fn capabilities(protocol_version: &str) -> CapabilitySnapshotV1 {
    serde_json::from_value(serde_json::json!({
        "schemaVersion": 1,
        "protocolVersion": protocol_version,
        "newSession": true,
        "resumeSession": true,
        "loadSession": true,
        "closeSession": true,
        "prompt": true,
        "cancel": true,
        "nativeSessionFork": false,
        "activeTurnSteer": false,
        "childConversationProjection": false,
        "childTranscriptRead": false,
        "collaborationEventProjection": false,
        "multiRootExtensionSchemaId": null,
        "modelCount": 0,
        "configCount": 0,
    }))
    .expect("capabilities")
}

#[test]
fn codex_ask_projection_requires_native_approval_evidence() {
    let codex = BindingId::new("bindingId", "codex-app-server").expect("Codex binding");
    assert!(!permission_requests_supported(
        &codex,
        &capabilities("codex-app-server-0.145.0-7b0ab167")
    ));
    let mut managed = capabilities(sage_acp_protocol::codex_protocol::PINNED_PROTOCOL_IDENTITY);
    managed.active_turn_steer = true;
    assert!(!permission_requests_supported(&codex, &managed));
    let mut observed = capabilities(sage_acp_protocol::codex_protocol::OBSERVED_PROTOCOL_IDENTITY);
    assert!(!permission_requests_supported(&codex, &observed));
    observed.active_turn_steer = true;
    let advertised = crate::acp::service::registry::access::access_modes(
        "codex-app-server",
        sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION,
        true,
    )
    .iter()
    .any(|mode| mode.id == sage_acp_protocol::access_mode::SessionAccessMode::Ask);
    assert_eq!(permission_requests_supported(&codex, &observed), advertised);

    let claude = BindingId::new("bindingId", "claude-agent-acp").expect("Claude binding");
    assert!(permission_requests_supported(&claude, &capabilities("1")));

    let unknown = BindingId::new("bindingId", "fixture").expect("fixture binding");
    assert!(!permission_requests_supported(
        &unknown,
        &capabilities("fixture-1")
    ));
}
