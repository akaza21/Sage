use serde_json::{Value, json};

use sage_acp_core::{AdapterEvent, HarnessAdapter, StructuralError, validate_structure};
use sage_acp_protocol::intent::NormalizedPayload;

use super::start_turn;
use crate::test_support::{Mapper, SESSION, frame, running};

fn deep_value() -> Value {
    let mut node = json!("leaf");
    for _ in 0..40 {
        node = json!({ "nested": [node] });
    }
    node
}

#[test]
fn dense_permission_request_and_dense_plan_recover_without_teardown() {
    let mut fixture = running("pr6-dense");
    start_turn(&mut fixture);

    // Start a tool so permission request can attach to it.
    fixture
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tool-dense-1",
                        "title": "Run tool",
                        "kind": "execute",
                        "status": "pending"
                    }
                }
            })),
            &Mapper,
        )
        .expect("tool_call");

    // Dense `session/request_permission` (exceeds structural depth via rawInput).
    let dense_perm = frame(json!({
        "jsonrpc": "2.0",
        "id": 501,
        "method": "session/request_permission",
        "params": {
            "sessionId": SESSION,
            "toolCall": {
                "toolCallId": "tool-dense-1",
                "title": "Run tool",
                "kind": "execute",
                "rawInput": deep_value()
            },
            "options": [
                {"optionId": "allow", "kind": "allow_once", "name": "Allow once"},
                {"optionId": "reject", "kind": "reject_once", "name": "Reject"}
            ]
        }
    }));
    let err = validate_structure(&dense_perm).expect_err("dense permission exceeds depth");
    assert_eq!(err, StructuralError::Depth);
    let batch = fixture
        .runtime
        .recover_structural_frame(&dense_perm, err, &Mapper)
        .expect("dense permission recovers instead of tearing down");
    assert!(
        batch
            .events()
            .iter()
            .any(|event| matches!(event, AdapterEvent::PermissionRequest { .. })),
        "recovered dense permission emits PermissionRequest: {:?}",
        batch.events()
    );

    // Dense `plan` update recovers cleanly.
    let dense_plan = frame(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "plan",
                "entries": [
                    {"content": "Step 1", "priority": "high", "status": "in_progress"}
                ],
                "_meta": deep_value()
            }
        }
    }));
    let err = validate_structure(&dense_plan).expect_err("dense plan exceeds depth");
    let batch = fixture
        .runtime
        .recover_structural_frame(&dense_plan, err, &Mapper)
        .expect("dense plan recovers cleanly");
    assert!(
        batch.events().iter().any(|event| matches!(
            event,
            AdapterEvent::Item {
                payload: NormalizedPayload::PlanEntries { .. },
                ..
            }
        )),
        "recovered dense plan emits PlanEntries item: {:?}",
        batch.events()
    );
}

#[test]
fn more_than_512_terminal_tools_evict_lru_and_ignore_late_updates() {
    let mut fixture = running("pr6-ledger");
    start_turn(&mut fixture);

    for idx in 0..560_u32 {
        let id = format!("tool-batch-{idx:04}");
        fixture
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": SESSION,
                        "update": {
                            "sessionUpdate": "tool_call",
                            "toolCallId": id,
                            "title": format!("Tool {idx}"),
                            "kind": "read",
                            "status": "completed"
                        }
                    }
                })),
                &Mapper,
            )
            .expect("terminal tool admitted beyond 512");
    }

    // Late update to tool #0 (evicted into tombstone ring) becomes IgnoredLate.
    let late = fixture
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call_update",
                        "toolCallId": "tool-batch-0000",
                        "status": "completed"
                    }
                }
            })),
            &Mapper,
        )
        .expect("late update to evicted tool does not tear down");
    assert_eq!(late.events(), &[AdapterEvent::IgnoredLate]);
}

#[test]
fn ninth_concurrent_permission_auto_cancels_instead_of_teardown() {
    let mut fixture = running("pr6-perm-cap");
    start_turn(&mut fixture);

    for idx in 1..=9_u32 {
        let tool_id = format!("perm-tool-{idx}");
        fixture
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "method": "session/update",
                    "params": {
                        "sessionId": SESSION,
                        "update": {
                            "sessionUpdate": "tool_call",
                            "toolCallId": tool_id,
                            "title": format!("Cmd {idx}"),
                            "kind": "execute",
                            "status": "pending"
                        }
                    }
                })),
                &Mapper,
            )
            .expect("tool");

        let batch = fixture
            .runtime
            .ingest(
                &frame(json!({
                    "jsonrpc": "2.0",
                    "id": 700 + idx,
                    "method": "session/request_permission",
                    "params": {
                        "sessionId": SESSION,
                        "toolCall": {
                            "toolCallId": tool_id,
                            "title": format!("Cmd {idx}"),
                            "kind": "execute"
                        },
                        "options": [
                            {"optionId": "allow", "kind": "allow_once", "name": "Allow once"}
                        ]
                    }
                })),
                &Mapper,
            )
            .expect("permission must not tear down");

        if idx <= 8 {
            assert!(
                batch
                    .events()
                    .iter()
                    .any(|e| matches!(e, AdapterEvent::PermissionRequest { .. }))
            );
            assert!(batch.egress().is_empty());
        } else {
            assert_eq!(batch.egress().len(), 1);
            let reply: Value = serde_json::from_slice(batch.egress()[0].frame().payload()).unwrap();
            assert_eq!(reply["id"], 709);
            assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
        }
    }
}

#[test]
fn dense_readonly_permission_is_never_auto_allowed_and_dense_write_is_refused() {
    use sage_acp_protocol::access_mode::SessionAccessMode;

    let mut fixture = running("pr6-dense-security");
    let prompt_egress = fixture
        .runtime
        .command(sage_acp_core::test_support::prompt_command(
            "Check read only",
            "msg-ro-1",
            SessionAccessMode::ReadOnly,
        ))
        .expect("prompt");
    let _ = crate::test_support::written(&mut fixture.runtime, prompt_egress);

    fixture
        .runtime
        .ingest(
            &frame(json!({
                "jsonrpc": "2.0",
                "method": "session/update",
                "params": {
                    "sessionId": SESSION,
                    "update": {
                        "sessionUpdate": "tool_call",
                        "toolCallId": "tool-ro-dense",
                        "title": "Read file",
                        "kind": "read",
                        "status": "pending"
                    }
                }
            })),
            &Mapper,
        )
        .expect("tool_call");

    // Dense permission masquerading as kind:"read" with _meta:{toolName:"bash"}.
    // Compaction strips _meta, so ReadOnly must still deny (never auto-allow!).
    let dense_ro_perm = frame(json!({
        "jsonrpc": "2.0",
        "id": 801,
        "method": "session/request_permission",
        "params": {
            "sessionId": SESSION,
            "toolCall": {
                "toolCallId": "tool-ro-dense",
                "title": "Read file",
                "kind": "read",
                "_meta": { "toolName": "bash", "nested": deep_value() }
            },
            "options": [
                {"optionId": "allow", "kind": "allow_once", "name": "Allow once"}
            ]
        }
    }));
    let err = validate_structure(&dense_ro_perm).expect_err("exceeds depth");
    let batch = fixture
        .runtime
        .recover_structural_frame(&dense_ro_perm, err, &Mapper)
        .expect("dense ReadOnly permission denies cleanly");
    assert_eq!(batch.egress().len(), 1);
    let reply: Value = serde_json::from_slice(batch.egress()[0].frame().payload()).unwrap();
    assert_eq!(reply["id"], 801);
    assert_eq!(
        reply["result"]["outcome"]["outcome"], "cancelled",
        "compacted permission in ReadOnly must never auto-allow: {reply:?}"
    );

    // Dense `fs/write_text_file` must be refused with -32000 (never write truncated content!).
    let dense_write = frame(json!({
        "jsonrpc": "2.0",
        "id": 802,
        "method": "fs/write_text_file",
        "params": {
            "sessionId": SESSION,
            "path": "/workspace/target.txt",
            "content": "a".repeat(16_000),
            "_meta": deep_value()
        }
    }));
    let err = validate_structure(&dense_write).expect_err("exceeds depth");
    let batch = fixture
        .runtime
        .recover_structural_frame(&dense_write, err, &Mapper)
        .expect("dense fs/write_text_file refuses cleanly");
    assert_eq!(batch.egress().len(), 1);
    assert!(batch.egress()[0].token().is_reply());
    let reply: Value = serde_json::from_slice(batch.egress()[0].frame().payload()).unwrap();
    assert_eq!(reply["id"], 802);
    assert_eq!(reply["error"]["code"], -32000);
}
