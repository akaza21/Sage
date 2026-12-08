use sage_acp_protocol::{
    contract::RequiredText,
    intent::{BindingId, CapabilitySnapshotV1},
};
use sage_acp_store::permission_requests_supported;

fn snapshot(protocol_version: &str) -> CapabilitySnapshotV1 {
    sage_acp_core::test_support::capabilities_with(|c| {
        c.protocol_version = RequiredText::new("protocolVersion", protocol_version).unwrap();
        c.resume_session = true;
        c.load_session = true;
    })
}

#[test]
fn codex_ask_projection_requires_native_approval_evidence() {
    let codex = BindingId::new("bindingId", "codex-app-server").expect("Codex binding");
    assert!(!permission_requests_supported(
        &codex,
        &snapshot("codex-app-server-0.145.0-7b0ab167")
    ));
    let mut managed = snapshot(sage_acp_protocol::codex_protocol::PINNED_PROTOCOL_IDENTITY);
    managed.active_turn_steer = true;
    assert!(!permission_requests_supported(&codex, &managed));
    let mut observed = snapshot(sage_acp_protocol::codex_protocol::OBSERVED_PROTOCOL_IDENTITY);
    assert!(!permission_requests_supported(&codex, &observed));
    observed.active_turn_steer = true;
    let advertised = crate::service::registry::access::access_modes(
        "codex-app-server",
        sage_acp_protocol::codex_protocol::PINNED_CODEX_VERSION,
        true,
    )
    .iter()
    .any(|mode| mode.id == sage_acp_protocol::access_mode::SessionAccessMode::Ask);
    assert_eq!(permission_requests_supported(&codex, &observed), advertised);

    let claude = BindingId::new("bindingId", "claude-agent-acp").expect("Claude binding");
    assert!(permission_requests_supported(&claude, &snapshot("1")));

    let unknown = BindingId::new("bindingId", "fixture").expect("fixture binding");
    assert!(!permission_requests_supported(
        &unknown,
        &snapshot("fixture-1")
    ));
}
