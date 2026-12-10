use serde_json::{Value, json};

use super::*;
use sage_acp_core::{AdapterEvent, HarnessAdapter, StructuralError};
use sage_acp_protocol::{intent::NormalizedPayload, lifecycle::TurnState};

#[test]
fn pi_60kib_tool_output_full_of_secrets_redacts_and_clips_without_frame_error() {
    let mut runtime = active(61);
    feed(&mut runtime, read_start("pi-sec-1", true), "tool start");
    let secret_lines = "token=sk-ant-api03-SECRETVALUE12345678901234567890\n".repeat(1_250);
    assert!(secret_lines.len() > 60_000 && secret_lines.len() < 65_536);
    let ended = feed(
        &mut runtime,
        json!({
            "type": "tool_execution_end",
            "toolCallId": "pi-sec-1",
            "toolName": "read",
            "isError": false,
            "result": { "content": [{ "type": "text", "text": secret_lines }] }
        }),
        "secret output must clip after redaction",
    );
    let output = ended
        .events()
        .iter()
        .find_map(|ev| match ev {
            AdapterEvent::Item {
                payload: NormalizedPayload::ToolCall { output_summary, .. },
                ..
            } => output_summary.as_ref().map(|s| s.as_str().to_owned()),
            _ => None,
        })
        .expect("clipped redacted output");
    assert!(output.len() <= 65_536);
    assert!(!output.contains("SECRETVALUE"));
}

#[test]
fn pi_tool_cache_budget_overflow_keeps_running_tool_alive() {
    let mut runtime = active(62);
    // Start a long-running tool and keep it open while crossing the 8 MiB snapshot budget.
    feed(&mut runtime, read_start("pi-running-1", true), "open tool");
    let chunk = "x".repeat(60_000);
    for idx in 0..145_u32 {
        let id = format!("pi-fill-{idx:03}");
        feed(&mut runtime, read_start(&id, true), "fill start");
        feed(
            &mut runtime,
            json!({
                "type": "tool_execution_update",
                "toolCallId": id,
                "toolName": "read",
                "partialResult": { "content": [{ "type": "text", "text": chunk }] }
            }),
            "fill update",
        );
    }
    // The original running tool must still accept updates and finish cleanly (no `Operation` kill).
    let finished = feed(
        &mut runtime,
        json!({
            "type": "tool_execution_end",
            "toolCallId": "pi-running-1",
            "toolName": "read",
            "isError": false,
            "result": { "content": [{ "type": "text", "text": "done" }] }
        }),
        "running tool must survive budget pressure",
    );
    assert!(any_event(&finished, |ev| matches!(
        ev,
        AdapterEvent::Item { .. }
    )));
}

#[test]
fn pi_more_than_512_tools_evict_lru_and_ignore_late_updates() {
    let mut runtime = active(63);
    for idx in 0..540_u32 {
        let id = format!("pi-many-{idx:04}");
        feed(&mut runtime, read_start(&id, true), "start");
        feed(
            &mut runtime,
            json!({
                "type": "tool_execution_end",
                "toolCallId": id,
                "toolName": "read",
                "isError": false,
                "result": { "content": [{ "type": "text", "text": "ok" }] }
            }),
            "end",
        );
    }
    let late = feed(
        &mut runtime,
        json!({
            "type": "tool_execution_update",
            "toolCallId": "pi-many-0000",
            "toolName": "read",
            "partialResult": { "content": [{ "type": "text", "text": "late" }] }
        }),
        "late update to evicted tool becomes IgnoredLate",
    );
    assert_eq!(late.events(), &[AdapterEvent::IgnoredLate]);
}

#[test]
fn pi_dense_agent_end_recovers_and_completes_turn() {
    let mut runtime = active(64);
    let messages: Vec<Value> = (0..600)
        .map(|i| {
            json!({
                "role": "assistant",
                "content": [{ "type": "text", "text": format!("msg {i}") }],
                "stopReason": "stop",
                "usage": { "input": 1, "output": 1 }
            })
        })
        .collect();
    let dense_end = frame(json!({
        "type": "agent_end",
        "messages": messages,
        "willRetry": false
    }));
    assert_eq!(
        runtime.validate_ingress(&dense_end),
        Err(StructuralError::ArrayTooLarge)
    );
    let recovered = runtime
        .recover_structural_frame(&dense_end, StructuralError::ArrayTooLarge, &Mapper)
        .expect("dense agent_end must recover cleanly");
    assert!(any_event(&recovered, |ev| matches!(
        ev,
        AdapterEvent::TurnSpend { .. }
    )));
    let settled = feed(
        &mut runtime,
        json!({"type": "agent_settled"}),
        "agent_settled",
    );
    assert!(any_event(&settled, |ev| matches!(
        ev,
        AdapterEvent::Turn {
            state: TurnState::Completed,
            ..
        }
    )));
}

#[test]
fn pi_second_message_start_closes_open_text_instead_of_operation_error() {
    let mut runtime = active(65);
    feed(
        &mut runtime,
        json!({"type": "message_start", "message": {"role": "assistant", "id": "m-1", "content": []}}),
        "first start",
    );
    feed(
        &mut runtime,
        json!({
            "type": "message_update",
            "assistantMessageEvent": {"type": "text_delta", "delta": "first reply"}
        }),
        "first delta",
    );
    let second = feed(
        &mut runtime,
        json!({"type": "message_start", "message": {"role": "assistant", "id": "m-2", "content": []}}),
        "second message_start must close first cleanly",
    );
    assert!(any_event(&second, |ev| matches!(
        ev,
        AdapterEvent::Item {
            lifecycle: sage_acp_protocol::lifecycle::ItemLifecycle::Completed,
            payload: NormalizedPayload::Text { .. },
            ..
        }
    )));
}
