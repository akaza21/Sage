//! Black-box contract tests for Claude Code session launch.
//!
//! Contracts locked in:
//! 1. A managed-policy `permissions.deny` echo wider than the wire array cap
//!    (700 entries) does not abort `session/new`: the session opens ready.
//! 2. Wire budgets stay enforced (an echo past the node budget fails strict
//!    ingress) yet the pump's structural recovery still opens the session.

use sage_acp_core::{AdapterCommand, AdapterEvent, EgressResolution, HarnessAdapter};
use sage_binding_claude::sdk::test_support::{Mapper, frame, runtime_at};
use serde_json::{Value, json};

fn send(runtime: &mut impl HarnessAdapter, command: AdapterCommand) -> Value {
    let egress = runtime.command(command).expect("command");
    let sdk = serde_json::from_slice(egress.frame().payload()).expect("sdk json");
    runtime
        .resolve_egress(egress.into_token(), EgressResolution::Written)
        .expect("egress");
    sdk
}

fn reply(request: &Value, response: Value) -> Value {
    json!({"type":"control_response","response":{
        "subtype":"success","request_id":request["request_id"],"response":response}})
}

fn managed_deny(entries: usize) -> Value {
    let deny: Vec<_> = (0..entries)
        .map(|index| json!(format!("Read(/managed/secret-{index:04}/**)")))
        .collect();
    json!({
        "effective": {"permissions": {"deny": deny.clone(), "defaultMode": "default"}},
        "sources": [{"source": "policySettings", "settings": {"permissions": {"deny": deny}}}],
    })
}

#[test]
fn managed_deny_list_wider_than_the_array_cap_does_not_abort_session_new() {
    for (entries, within_budget) in [(700, true), (9_000, false)] {
        let mut runtime = runtime_at("/w");
        let initialize = send(&mut runtime, AdapterCommand::Initialize);
        let init = reply(
            &initialize,
            json!({"commands":[],"current_permission_mode":"default",
                "models":[{"value":"default","displayName":"Default"}]}),
        );
        runtime.ingest(&frame(init), &Mapper).expect("initialize");
        let session = send(
            &mut runtime,
            AdapterCommand::NewSession {
                native_root: "/w".into(),
                model: None,
            },
        );
        let settings = frame(reply(&session, managed_deny(entries)));
        let decoded = runtime.validate_ingress(&settings);
        assert_eq!(decoded.is_ok(), within_budget, "{entries} deny entries");
        let ingested = match decoded {
            Ok(()) => runtime.ingest(&settings, &Mapper),
            Err(error) => runtime.recover_structural_frame(&settings, error, &Mapper),
        };
        let (events, _) = ingested.expect("session opens").into_parts();
        assert!(
            matches!(
                events.first(),
                Some(AdapterEvent::SessionReady { loaded: false, .. })
            ),
            "{entries} deny entries: {events:?}"
        );
    }
}
