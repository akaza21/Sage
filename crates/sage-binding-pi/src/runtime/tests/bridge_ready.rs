use super::*;

#[test]
fn missing_or_mismatched_bridge_handshake_fails_closed_before_initialization() {
    for announcement in [
        None,
        Some(json!({"type":"extension_ui_request","method":"setStatus",
        "statusKey":"sage.pi.ready.v1","statusText":"{\"version\":1,\"digest\":\"wrong\"}"})),
    ] {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut runtime = fixture_runtime(99);
        runtime.enable_bridge(sage_workspace::Workspace::open("project", "root-pi", root).unwrap());
        if let Some(value) = announcement {
            let error = runtime
                .ingest(&frame(value), &Mapper)
                .err()
                .expect("reject digest");
            assert!(error.to_string().contains("approval bridge"));
        } else {
            let initialize = runtime.command(AdapterCommand::Initialize).unwrap();
            let sent = deliver(&mut runtime, initialize);
            let error = runtime
                .ingest(&response(&sent, json!({})), &Mapper)
                .err()
                .expect("missing handshake");
            assert!(error.to_string().contains("approval bridge"));
        }
        assert!(
            runtime
                .command(sage_acp_core::test_support::prompt_command(
                    "hello",
                    "blocked",
                    sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly
                ))
                .is_err()
        );
    }
}
