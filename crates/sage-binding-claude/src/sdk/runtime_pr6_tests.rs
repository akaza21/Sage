use serde_json::{Value, json};

use super::super::*;
use super::{ingest, prompted, tool_result, tool_use};
use sage_acp_core::{
    EnvelopeReason, EnvelopeSpec, NoResources, StructuralError, scan_envelope,
    test_support::json_frame,
};
use sage_acp_protocol::intent::NormalizedPayload;

#[test]
fn an_approval_request_too_large_or_too_deep_to_read_is_refused_without_a_card() {
    let mut runtime = prompted();
    let request = |id: &str, input: Value| {
        json!({"type":"control_request","request_id":id,"request":{
            "subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"t1","input":input}})
    };
    let large = request("large", json!({"cmd":"x".repeat(2_000)})).to_string();
    let large = scan_envelope(
        large.as_bytes(),
        EnvelopeSpec::CLAUDE_STREAM_JSON,
        EnvelopeReason::Oversize,
    );
    let large = runtime.accept_oversized_request(&large).unwrap().unwrap();
    let mut deep = json!("leaf");
    for _ in 0..40 {
        deep = json!({"nested":[deep]});
    }
    let deep = json_frame(&request("deep", deep));
    let error = runtime.validate_ingress(&deep).unwrap_err();
    assert_eq!(error, StructuralError::Depth);
    let deep = runtime
        .recover_structural_frame(&deep, error, &NoResources)
        .unwrap();
    for (id, batch) in [("large", large), ("deep", deep)] {
        let opened = |event: &AdapterEvent| matches!(event, AdapterEvent::PermissionRequest { .. });
        assert!(!batch.events().iter().any(opened), "{id}");
        let [refusal] = batch.egress() else {
            panic!("{id} is answered once");
        };
        assert!(refusal.token().is_reply(), "{id}");
        let wire: Value = serde_json::from_slice(refusal.frame().payload()).unwrap();
        assert_eq!(wire["type"], "control_response", "{id}");
        assert_eq!(wire["response"]["subtype"], "error", "{id}");
        assert_eq!(wire["response"]["request_id"], id);
    }
}

#[test]
fn final_tool_output_over_64kib_is_redacted_and_clipped_not_dropped() {
    let mut runtime = prompted();
    let command = json!({"command":"cat big.log"});
    ingest(&mut runtime, tool_use("m", "big", "Bash", command));
    let mut result = tool_result("big", false);
    result["message"]["content"][0]["content"] = json!(format!(
        "prefix token=sk-ant-api03-ABCDEFGH12345678901234567890 {}",
        "line-body-0123456789\n".repeat(4_000)
    ));
    let (events, _) = ingest(&mut runtime, result);
    let output = events
        .iter()
        .find_map(|event| match event {
            AdapterEvent::Item {
                payload: NormalizedPayload::ToolCall { output_summary, .. },
                ..
            } => output_summary.as_ref(),
            _ => None,
        })
        .expect("the output is clipped, not dropped")
        .as_str();
    assert!(output.starts_with("prefix") && output.len() <= 65_536);
    assert!(!output.contains("sk-ant-api03-ABCDEFGH"));
}

#[test]
fn a_turn_may_run_more_tools_than_sage_keeps_track_of() {
    let mut runtime = prompted();
    for index in 0..1_050 {
        let (message, id) = (format!("m{index}"), format!("t{index}"));
        let input = json!({"file_path":"/w/a.txt"});
        ingest(&mut runtime, tool_use(&message, &id, "Read", input));
        ingest(&mut runtime, tool_result(&id, false));
    }
}
