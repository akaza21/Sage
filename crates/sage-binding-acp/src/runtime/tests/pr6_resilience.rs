use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterEvent, HarnessAdapter, NativeRuntime, test_support::prompt_command,
    validate_structure,
};
use sage_acp_protocol::{access_mode::SessionAccessMode, intent::NormalizedPayload};

use super::{assert_refused_reply, start_turn, tool_call};
use crate::test_support::*;

fn deep_value() -> Value {
    let mut node = json!("leaf");
    for _ in 0..40 {
        node = json!({ "nested": [node] });
    }
    node
}

fn allow_once() -> Value {
    json!([{"optionId": "allow", "kind": "allow_once", "name": "Allow once"}])
}

fn recover_dense(runtime: &mut NativeRuntime, value: Value) -> AdapterBatch {
    let dense = frame(value);
    let error = validate_structure(&dense).expect_err("exceeds depth");
    runtime
        .recover_structural_frame(&dense, error, &Mapper)
        .expect("dense frame recovers instead of tearing down")
}

#[test]
fn dense_permission_request_and_dense_plan_recover_without_teardown() {
    let mut fixture = running("pr6-dense");
    start_turn(&mut fixture);
    let tool = tool_call("tool-dense-1", "execute", "pending");
    session_update(&mut fixture.runtime, tool.clone());

    let mut dense_tool = tool;
    dense_tool["rawInput"] = deep_value();
    let batch = recover_dense(
        &mut fixture.runtime,
        permission_request(501, dense_tool, allow_once()),
    );
    assert!(has_card(&batch), "{:?}", batch.events());

    let batch = recover_dense(
        &mut fixture.runtime,
        json!({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "plan",
                "entries": [{"content": "Step 1", "priority": "high", "status": "in_progress"}],
                "_meta": deep_value()
            }
        }}),
    );
    assert!(
        batch.events().iter().any(|event| matches!(
            event,
            AdapterEvent::Item {
                payload: NormalizedPayload::PlanEntries { .. },
                ..
            }
        )),
        "{:?}",
        batch.events()
    );
}

#[test]
fn more_than_512_terminal_tools_evict_lru_and_ignore_late_updates() {
    let mut fixture = running("pr6-ledger");
    start_turn(&mut fixture);
    for idx in 0..560_u32 {
        let tool = tool_call(&format!("tool-{idx}"), "read", "completed");
        session_update(&mut fixture.runtime, tool);
    }
    let late = session_update(
        &mut fixture.runtime,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": "tool-0", "status": "completed"}),
    );
    assert_eq!(late.events(), &[AdapterEvent::IgnoredLate]);
}

#[test]
fn ninth_concurrent_permission_auto_cancels_instead_of_teardown() {
    let mut fixture = running("pr6-perm-cap");
    start_turn(&mut fixture);
    for idx in 1..=9_u64 {
        let tool = tool_call(&format!("perm-tool-{idx}"), "execute", "pending");
        session_update(&mut fixture.runtime, tool.clone());
        let batch = ingest(
            &mut fixture.runtime,
            permission_request(idx, tool, allow_once()),
        );
        assert_eq!(has_card(&batch), idx <= 8, "request {idx}");
        assert_eq!(batch.egress().is_empty(), idx <= 8, "request {idx}");
        if idx == 9 {
            let reply = wire(&batch.egress()[0]);
            assert_eq!(reply["id"], 9);
            assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
        }
    }
}

#[test]
fn dense_readonly_permission_is_never_auto_allowed_and_dense_write_is_refused() {
    let mut fixture = running("pr6-dense-security");
    let prompt = fixture
        .runtime
        .command(prompt_command(
            "Check",
            "msg-ro-1",
            SessionAccessMode::ReadOnly,
        ))
        .expect("prompt");
    written(&mut fixture.runtime, prompt);
    let mut tool = tool_call("tool-ro-dense", "read", "pending");
    session_update(&mut fixture.runtime, tool.clone());

    // Compaction strips `_meta`, so a request that hides its real tool there must be denied.
    tool["_meta"] = json!({"toolName": "bash", "nested": deep_value()});
    let batch = recover_dense(
        &mut fixture.runtime,
        permission_request(801, tool, allow_once()),
    );
    assert_eq!(batch.egress().len(), 1);
    let reply = wire(&batch.egress()[0]);
    assert_eq!(reply["id"], 801);
    assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");

    let batch = recover_dense(
        &mut fixture.runtime,
        json!({"jsonrpc": "2.0", "id": 802, "method": "fs/write_text_file", "params": {
            "sessionId": SESSION,
            "path": "/workspace/target.txt",
            "content": "truncated content must never be written",
            "_meta": deep_value()
        }}),
    );
    assert_refused_reply(&batch, 802);
}
