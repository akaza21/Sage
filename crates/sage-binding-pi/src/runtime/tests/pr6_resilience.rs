use serde_json::json;

use super::*;
use sage_acp_core::{AdapterEvent, HarnessAdapter, StructuralError};
use sage_acp_protocol::{intent::NormalizedPayload, lifecycle::TurnState};

#[test]
fn pi_60kib_tool_output_full_of_secrets_redacts_and_clips_without_frame_error() {
    let mut runtime = active(61);
    feed(&mut runtime, read_start("pi-sec-1", true), "tool start");
    let secret_lines = "token=sk-ant-api03-SECRETVALUE12345678901234567890\n".repeat(1_250);
    assert!(secret_lines.len() > 60_000 && secret_lines.len() < 65_536);
    let end = tool_end("pi-sec-1", text_content(&secret_lines));
    let ended = feed(&mut runtime, end, "secret output must clip after redaction");
    let NormalizedPayload::ToolCall {
        output_summary: Some(output),
        ..
    } = sole_item(&ended).0
    else {
        panic!("clipped redacted output: {:?}", ended.events());
    };
    let output = output.as_str();
    assert!(output.len() <= 65_536);
    assert!(!output.contains("SECRETVALUE"));
}

#[test]
fn pi_tool_cache_budget_overflow_keeps_running_tool_alive() {
    let mut runtime = active(62);
    feed(&mut runtime, read_start("running", true), "open tool");
    let chunk = "\"".repeat(60_000);
    for idx in 0..75_u32 {
        let id = format!("fill-{idx}");
        feed(&mut runtime, read_start(&id, true), "fill start");
        let update = tool_update(&id, text_content(&chunk));
        feed(&mut runtime, update, "fill update");
    }
    let end = tool_end("running", text_content("done"));
    let finished = feed(&mut runtime, end, "running tool survives budget pressure");
    assert!(matches!(finished.events(), [AdapterEvent::Item { .. }]));
}

#[test]
fn pi_more_than_512_tools_evict_lru_and_ignore_late_updates() {
    let mut runtime = active(63);
    for idx in 0..540_u32 {
        let id = format!("many-{idx}");
        feed(&mut runtime, read_start(&id, true), "start");
        feed(&mut runtime, tool_end(&id, text_content("ok")), "end");
    }
    let update = tool_update("many-0", text_content("late"));
    let late = feed(&mut runtime, update, "late update to an evicted tool");
    assert_eq!(late.events(), &[AdapterEvent::IgnoredLate]);
}

#[test]
fn pi_dense_agent_end_recovers_and_completes_turn() {
    let mut runtime = active(64);
    let message = json!({"role":"assistant","content":text_content("hello"),"stopReason":"stop",
        "usage":{"input":1,"output":1}});
    let dense_end = frame(json!({"type":"agent_end","messages":vec![message; 600],
        "willRetry":false}));
    assert_eq!(
        runtime.validate_ingress(&dense_end),
        Err(StructuralError::ArrayTooLarge)
    );
    let recovered = runtime
        .recover_structural_frame(&dense_end, StructuralError::ArrayTooLarge, &Mapper)
        .expect("dense agent_end must recover cleanly");
    assert!(any_event(&recovered, |ev| matches!(
        ev,
        AdapterEvent::Usage { .. }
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
    let start = |id: &str| json!({"type":"message_start","message":{"role":"assistant","id":id,"content":[]}});
    feed(&mut runtime, start("m-1"), "first start");
    feed(&mut runtime, text_delta("first reply"), "first delta");
    let second = feed(&mut runtime, start("m-2"), "second start closes the first");
    assert!(matches!(
        sole_item(&second),
        (NormalizedPayload::Text { .. }, ItemLifecycle::Completed)
    ));
}
