use serde_json::{Value, json};

use super::super::fixture::*;
use super::super::*;
use super::prompted;
use sage_acp_core::{EnvelopeReason, EnvelopeSpec, scan_envelope};
use sage_acp_protocol::intent::NormalizedPayload;

#[test]
fn oversized_control_request_emits_refusal_on_reply_lane() {
    let mut runtime = prompted();
    let payload = format!(
        r#"{{"type":"control_request","request_id":"req-big-1","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{"cmd":"{}"}}}}}}"#,
        "x".repeat(2_000)
    );
    let scanned = scan_envelope(
        payload.as_bytes(),
        EnvelopeSpec::CLAUDE_STREAM_JSON,
        EnvelopeReason::Oversize,
    );
    let id = scanned.id.expect("request_id scanned");
    let batch = runtime
        .accept_oversized_request(&id, scanned.method.as_ref(), payload.len() as u64)
        .expect("refusal must not fail")
        .expect("refusal batch");
    assert_eq!(batch.egress().len(), 1);
    assert!(batch.egress()[0].token().is_reply());
    let wire: Value = serde_json::from_slice(batch.egress()[0].frame().payload()).unwrap();
    assert_eq!(wire["type"], "control_response");
    assert_eq!(wire["response"]["subtype"], "error");
    assert_eq!(wire["response"]["request_id"], "req-big-1");
}

#[test]
fn dense_control_request_is_refused_instead_of_echoing_corrupted_input() {
    use sage_acp_core::{StructuralError, test_support::json_frame, validate_structure};

    let mut runtime = prompted();
    let mut deep = json!("leaf");
    for _ in 0..40 {
        deep = json!({ "nested": [deep] });
    }
    let dense_req = json_frame(json!({
        "type": "control_request",
        "request_id": "req-dense-1",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "tool_use_id": "toolu_dense_1",
            "input": { "command": "echo ok", "deep": deep }
        }
    }));
    let err = validate_structure(&dense_req).expect_err("exceeds depth");
    assert_eq!(err, StructuralError::Depth);
    let batch = runtime
        .recover_structural_frame(&dense_req, err, &NoResources)
        .expect("dense control_request refuses cleanly");
    assert!(
        !batch
            .events()
            .iter()
            .any(|ev| matches!(ev, AdapterEvent::PermissionRequest { .. })),
        "compacted control_request must never open a permission card with corrupted input"
    );
    assert_eq!(batch.egress().len(), 1);
    assert!(batch.egress()[0].token().is_reply());
    let wire: Value = serde_json::from_slice(batch.egress()[0].frame().payload()).unwrap();
    assert_eq!(wire["type"], "control_response");
    assert_eq!(wire["response"]["subtype"], "error");
    assert_eq!(wire["response"]["request_id"], "req-dense-1");
}

#[test]
fn final_tool_output_over_64kib_is_redacted_and_clipped_not_dropped() {
    let mut runtime = prompted();
    ingest(
        &mut runtime,
        json!({
            "type": "assistant",
            "message": {
                "id": "msg-big-out",
                "role": "assistant",
                "content": [
                    {
                        "type": "tool_use",
                        "id": "toolu_big_1",
                        "name": "Bash",
                        "input": {"command": "cat big.log"}
                    }
                ]
            }
        }),
    );
    let big_output = format!(
        "prefix token=sk-ant-api03-ABCDEFGH12345678901234567890 {}\n",
        "line-body-0123456789\n".repeat(4_000)
    );
    assert!(big_output.len() > 65_536);
    let batch = ingest(
        &mut runtime,
        json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [
                    {
                        "type": "tool_result",
                        "tool_use_id": "toolu_big_1",
                        "content": big_output,
                        "is_error": false
                    }
                ]
            }
        }),
    );
    let output_summary = batch
        .events()
        .iter()
        .find_map(|ev| match ev {
            AdapterEvent::Item {
                payload: NormalizedPayload::ToolCall { output_summary, .. },
                ..
            } => output_summary.as_ref().map(|s| s.as_str().to_owned()),
            _ => None,
        })
        .expect("output over 64 KiB must be clipped, not dropped");
    assert!(output_summary.len() <= 65_536);
    assert!(!output_summary.contains("sk-ant-api03-ABCDEFGH"));
}

#[test]
fn missing_type_frame_is_ignored_without_teardown() {
    let mut runtime = prompted();
    let batch = ingest(&mut runtime, json!({"unexpected": true}));
    assert_eq!(batch.events(), &[AdapterEvent::Absorbed]);
}

#[test]
fn more_than_1024_terminal_tools_evict_via_ledger_without_batch_count() {
    let mut runtime = prompted();
    for idx in 0..1_050_u32 {
        let tool_id = format!("toolu_many_{idx:04}");
        ingest(
            &mut runtime,
            json!({
                "type": "assistant",
                "message": {
                    "id": format!("msg-many-{idx}"),
                    "role": "assistant",
                    "content": [
                        {
                            "type": "tool_use",
                            "id": tool_id,
                            "name": "Read",
                            "input": {"file_path": "/w/a.txt"}
                        }
                    ]
                }
            }),
        );
        ingest(
            &mut runtime,
            json!({
                "type": "user",
                "message": {
                    "role": "user",
                    "content": [
                        {
                            "type": "tool_result",
                            "tool_use_id": format!("toolu_many_{idx:04}"),
                            "content": "ok",
                            "is_error": false
                        }
                    ]
                }
            }),
        );
    }
}
