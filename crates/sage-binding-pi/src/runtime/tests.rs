use serde_json::{Value, json};

mod bridge;
mod bridge_ready;
mod harness;
mod pr6_resilience;

use super::*;
use crate::test_support::*;
use harness::*;
use sage_acp_core::{
    AdapterCommand, AdapterEvent, AdapterRuntimeError, EgressResolution, HarnessAdapter,
    test_support::prompt_command,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::{RequiredText, SageServerRequestId},
    intent::{ExternalId, NormalizedPayload, ToolCategory},
    lifecycle::ItemLifecycle,
    permissions::PermissionDecision,
};

#[test]
fn advertised_pi_read_only_policy_emits_only_admitted_prompt() {
    let capabilities =
        sage_acp_core::admitted_modes("pi-rpc", true, Err(sage_acp_core::Unavailable::Missing));
    assert_eq!(capabilities.len(), 1);
    assert_eq!(capabilities[0].id, SessionAccessMode::ReadOnly);
    let mut runtime = fixture_runtime(31);
    ready(&mut runtime);
    let egress = runtime
        .command(prompt_command("inspect", "admitted-pi", capabilities[0].id))
        .unwrap();
    assert_eq!(request(&egress)["type"], "prompt");
}

#[test]
fn pi_thinking_delta_projects_thought_summary_not_assistant_text() {
    let mut runtime = active(31);
    feed(
        &mut runtime,
        json!({"type":"message_start"}),
        "message start",
    );
    let delta = json!({"type":"thinking_delta","contentIndex":0,"delta":"Check the fixture"});
    let batch = feed(&mut runtime, assistant(delta), "thinking delta");
    assert!(matches!(sole_item(&batch),
        (NormalizedPayload::ThoughtSummary { summary, .. }, ItemLifecycle::Streaming)
            if summary.as_str() == "Check the "));
    let end = json!({"type":"thinking_end","contentIndex":0,"content":"Check the fixture"});
    let completed = feed(&mut runtime, assistant(end), "thinking end");
    assert!(matches!(sole_item(&completed),
        (NormalizedPayload::ThoughtSummary { summary, .. }, ItemLifecycle::Completed)
            if summary.as_str() == "Check the fixture"));
}

#[test]
fn pi_read_tool_projects_bounded_result_without_losing_identity() {
    let mut runtime = active(33);
    feed(&mut runtime, read_start("read-result", true), "read start");
    let update = tool_update("read-result", text_content("first line"));
    let batch = feed(&mut runtime, update, "read update");
    assert!(matches!(sole_item(&batch),
        (NormalizedPayload::ToolCall { category: ToolCategory::Read, output_summary: Some(summary), .. }, _)
            if summary.as_str() == "first line"));
    let empty = tool_update("read-result", json!([]));
    let batch = feed(&mut runtime, empty, "empty replacement snapshot");
    assert!(matches!(
        sole_item(&batch),
        (
            NormalizedPayload::ToolCall {
                output_summary: None,
                ..
            },
            _
        )
    ));
    let end = tool_end("read-result", text_content("final line"));
    let batch = feed(&mut runtime, end, "read end");
    assert!(matches!(sole_item(&batch),
        (NormalizedPayload::ToolCall { category: ToolCategory::Read, output_summary: Some(summary), .. }, _)
            if summary.as_str() == "final line"));
}

#[test]
fn initialize_is_strictly_staged_and_delivery_outcomes_do_not_replay() {
    let initialized = |epoch: u64| {
        let mut runtime = fixture_runtime(epoch);
        let first = runtime.command(AdapterCommand::Initialize).expect("first");
        (runtime, first.into_token())
    };
    let (mut ordered, token) = initialized(1);
    assert_eq!(
        ordered.resolve_egress(token.clone(), EgressResolution::Written),
        Err(AdapterRuntimeError::EgressIntent)
    );
    ordered
        .resolve_egress(token.clone(), EgressResolution::Queued)
        .expect("queued");
    ordered
        .resolve_egress(token, EgressResolution::Written)
        .expect("written after queue");

    let (mut rejected, token) = initialized(2);
    rejected
        .resolve_egress(token, EgressResolution::QueueRejected)
        .expect("queue rollback");
    assert!(rejected.command(AdapterCommand::Initialize).is_ok());

    let (mut zero, token) = initialized(3);
    zero.resolve_egress(token.clone(), EgressResolution::Queued)
        .expect("queued");
    zero.resolve_egress(token, EgressResolution::WriteZeroBytes)
        .expect("zero-byte rollback");
    assert!(zero.command(AdapterCommand::Initialize).is_ok());

    let (mut unknown, token) = initialized(4);
    unknown
        .resolve_egress(token, EgressResolution::DeliveryUnknown)
        .expect("unknown recorded");
    assert!(matches!(
        unknown.command(AdapterCommand::Initialize),
        Err(AdapterRuntimeError::Operation)
    ));

    let (mut malformed, _) = initialized(11);
    assert!(matches!(
        malformed.ingest(&frame(json!("invalid")), &Mapper),
        Err(AdapterRuntimeError::Frame)
    ));
    assert!(matches!(
        malformed.command(AdapterCommand::Initialize),
        Err(AdapterRuntimeError::Operation)
    ));

    let (mut forged, _) = initialized(5);
    let forged_reply = json!({"type":"response","id":"pi-5-2","command":"get_available_models",
        "success":true,"data":{"models":[]}});
    assert!(matches!(
        forged.ingest(&frame(forged_reply), &Mapper),
        Err(AdapterRuntimeError::Frame)
    ));
}

#[test]
fn lifecycle_models_text_tools_usage_cancel_and_unavailable_commands_are_normalized() {
    let mut runtime = fixture_runtime(6);
    initialize(&mut runtime);
    let capabilities = runtime.capabilities().expect("capabilities");
    assert!(capabilities.new_session && capabilities.prompt && capabilities.cancel);
    assert!(capabilities.resume_session);
    assert!(!capabilities.load_session && !capabilities.close_session);
    let pi_session = || ExternalId::new("id", "pi-session").expect("id");
    for command in [
        AdapterCommand::ResumeSession {
            external_session_id: pi_session(),
            native_root: r"C:\repo".into(),
            model: None,
        },
        AdapterCommand::LoadSession {
            external_session_id: pi_session(),
        },
        AdapterCommand::CloseSession,
        AdapterCommand::NewSession {
            native_root: r"C:\repo".into(),
            model: Some(RequiredText::new("model", "other:model").expect("model")),
        },
    ] {
        assert!(matches!(
            runtime.command(command),
            Err(AdapterRuntimeError::UnsupportedCommand)
        ));
    }
    let session = runtime
        .command(AdapterCommand::NewSession {
            native_root: r"C:\private\must-not-enter-wire".into(),
            model: Some(RequiredText::new("model", "openai:gpt").expect("model")),
        })
        .expect("new session");
    assert!(!String::from_utf8_lossy(session.frame().payload()).contains("private"));
    let value = deliver(&mut runtime, session);
    respond(&mut runtime, &value, opened(), "session");
    running(&mut runtime);

    let start = feed(&mut runtime, json!({"type":"message_start"}), "text start");
    assert!(matches!(start.events(), [AdapterEvent::Absorbed]));
    let first = feed(&mut runtime, text_delta("hello "), "delta");
    let [
        AdapterEvent::Item {
            id,
            payload: NormalizedPayload::Text { .. },
            ..
        },
    ] = first.events()
    else {
        panic!("text item")
    };
    assert_eq!(
        id.turn_client_message_id.as_ref().expect("client").as_str(),
        "client-pi-1"
    );
    let second = feed(&mut runtime, text_delta("world"), "second delta");
    assert!(
        matches!(sole_item(&second), (NormalizedPayload::Text { text, .. }, _) if text.as_str() == "hello "),
        "a word still arriving is held back"
    );
    let completed = feed(&mut runtime, json!({"type":"message_end"}), "text end");
    assert!(matches!(sole_item(&completed),
        (NormalizedPayload::Text { text, .. }, _) if text.as_str() == "hello world"));
    let tool = feed(&mut runtime, read_start("read-1", false), "tool");
    assert!(matches!(
        sole_item(&tool),
        (NormalizedPayload::ToolCall { .. }, _)
    ));
    let finished = json!({"type":"tool_execution_end","toolCallId":"read-1","isError":false});
    feed(&mut runtime, finished, "tool end");
    let cancel = runtime.command(AdapterCommand::Cancel).expect("cancel");
    assert!(cancel.token().is_control() && cancel.token().is_cancel());
    assert_eq!(request(&cancel)["type"], "abort");
    deliver(&mut runtime, cancel);
    let agent_end = json!({"type":"agent_end","messages":[{"role":"assistant","content":[],"stopReason":"aborted","usage":{"input":2,"output":1}}],"willRetry":false});
    let ended = feed(&mut runtime, agent_end, "agent end");
    assert!(matches!(ended.events(), [AdapterEvent::Usage { .. }]));
    let terminal = feed(&mut runtime, json!({"type":"agent_settled"}), "settled");
    assert!(matches!(
        terminal.events(),
        [AdapterEvent::Turn {
            state: sage_acp_protocol::lifecycle::TurnState::Cancelled,
            ..
        }]
    ));
}

#[test]
fn a_pi_choice_answer_does_not_emit_denial_and_records_resolved_allowed() {
    let mut runtime = active(7);
    let ask = json!({"type":"extension_ui_request","id":"write-1","method":"select",
        "title":"Allow tool?","options":["Allow","Block"]});
    let batch = feed(&mut runtime, ask, "permission");
    assert!(matches!(
        batch.events(),
        [AdapterEvent::PermissionRequest {
            payload: NormalizedPayload::PermissionRequest {
                category: ToolCategory::Other,
                ..
            },
            ..
        }]
    ));
    assert!(batch.egress().is_empty());
    let AdapterEvent::PermissionRequest {
        external_request_id,
        ..
    } = &batch.events()[0]
    else {
        panic!("permission request")
    };
    assert_eq!(external_request_id.as_str(), "write-1");
    let answer = json!([{"questionId":"answer","selectedOption":"Allow"}]);
    let decision = PermissionDecision::Answer(serde_json::from_value(answer).unwrap());
    let allow = runtime
        .command(resolve_permission("write-1", decision))
        .expect("allow once");
    assert!(!allow.token().is_mandatory());
    assert_eq!(allow.token().allow_request(), Some("write-1"));
    let body = request(&allow);
    assert_eq!(body["type"], "extension_ui_response");
    assert_eq!(body["id"], "write-1");
    assert_eq!(body["value"], "Allow");
    runtime
        .resolve_egress(allow.token().clone(), EgressResolution::Queued)
        .expect("queued");
    runtime
        .resolve_egress(allow.into_token(), EgressResolution::Written)
        .expect("written");
}

#[test]
fn allow_once_on_pi_rejects_an_ambiguous_select_option() {
    let mut runtime = active(13);
    let ask = json!({"type":"extension_ui_request","id":"disallow-1","method":"select",
        "title":"Allow tool?","options":["Disallow","Block"]});
    feed(&mut runtime, ask, "permission");
    assert!(matches!(
        runtime.command(resolve_permission(
            "disallow-1",
            PermissionDecision::AllowOnce
        )),
        Err(AdapterRuntimeError::UnsupportedCommand)
    ));
}

#[test]
fn durable_permission_id_correlates_to_pi_request_id() {
    let mut runtime = active(12);
    let ask = json!({"type":"extension_ui_request","id":"pi-correlation","method":"confirm",
        "title":"Allow tool?","message":"Allow write?"});
    let batch = feed(&mut runtime, ask, "permission");
    let AdapterEvent::PermissionRequest {
        external_request_id,
        ..
    } = &batch.events()[0]
    else {
        panic!("permission request")
    };
    assert_eq!(external_request_id.as_str(), "pi-correlation");
}

#[test]
fn malformed_unknown_and_capacity_plus_one_are_bounded() {
    let mut runtime = fixture_runtime(9);
    assert!(matches!(
        runtime.ingest(&frame(json!("invalid")), &Mapper),
        Err(AdapterRuntimeError::Frame)
    ));
    ready(&mut runtime);
    running(&mut runtime);
    let unknown = feed(&mut runtime, json!({"type":"future_event"}), "unknown");
    assert!(matches!(unknown.events(), [AdapterEvent::Unsupported(_)]));

    let mut full = fixture_runtime(10);
    initialize(&mut full);
    for _ in 0..16 {
        full.command(AdapterCommand::ModelPage { cursor: None })
            .expect("bounded request");
    }
    assert!(matches!(
        full.command(AdapterCommand::ModelPage { cursor: None }),
        Err(AdapterRuntimeError::Operation)
    ));
}

#[test]
fn split_chunk_secrets_and_paths_are_redacted_after_snapshot_join() {
    let mut runtime = active(14);
    feed(&mut runtime, json!({"type":"message_start"}), "start");
    let mut rendered = String::new();
    for delta in [
        "Bearer ",
        "token-secret ",
        "C:",
        r"\Users\private ",
        "sk-",
        "private",
    ] {
        let batch = feed(&mut runtime, text_delta(delta), "chunk");
        rendered = format!("{:?}", batch.events());
    }
    assert!(rendered.contains("Bearer"));
    assert!(!rendered.contains("token-secret"));
    assert!(rendered.contains(r"C:\\Users\\private "));
    assert!(!rendered.contains("sk-"));
}

#[test]
fn dense_pi_tool_execution_recovers_while_dense_ui_request_fails_closed() {
    use sage_acp_core::StructuralError;

    let mut runtime = active(41);
    feed(&mut runtime, read_start("pi-tool-1", true), "tool start");
    let lines: Vec<_> = (0..700)
        .map(|i| json!({"type": "text", "text": format!("line {i}")}))
        .collect();
    let dense_end = frame(
        json!({"type": "tool_execution_end", "toolCallId": "pi-tool-1",
        "toolName": "read", "isError": false, "result": { "content": lines }}),
    );
    assert_eq!(
        runtime.validate_ingress(&dense_end),
        Err(StructuralError::ArrayTooLarge)
    );
    let recovered = runtime
        .recover_structural_frame(&dense_end, StructuralError::ArrayTooLarge, &Mapper)
        .expect("dense Pi tool_execution_end recovers cleanly");
    assert!(
        any_event(&recovered, |event| matches!(
            event,
            AdapterEvent::Item { .. }
        )),
        "tool end should still project: {:?}",
        recovered.events()
    );

    let dense_ui = frame(
        json!({"type": "extension_ui_request", "id": "ui-1", "method": "select", "options": vec!["a"; 700]}),
    );
    let cancelled = runtime
        .recover_structural_frame(&dense_ui, StructuralError::ArrayTooLarge, &Mapper)
        .expect("dense extension_ui_request auto-cancels instead of tearing down");
    assert_eq!(cancelled.events(), &[AdapterEvent::IgnoredLate]);
    assert_eq!(cancelled.egress().len(), 1);
    assert!(cancelled.egress()[0].token().is_reply());
    let cancel_wire: Value =
        serde_json::from_slice(cancelled.egress()[0].frame().payload()).unwrap();
    assert_eq!(cancel_wire["type"], "extension_ui_response");
    assert_eq!(cancel_wire["id"], "ui-1");
    assert_eq!(cancel_wire["cancelled"], true);
}

#[test]
fn resuming_a_chat_whose_file_is_gone_reports_a_missing_session() {
    let dir = std::env::temp_dir().join(format!("sage-pi-gone-{}", uuid::Uuid::new_v4()));
    let mut runtime = fixture_runtime(1);
    initialize_with(
        &mut runtime,
        json!({"model":{"provider":"openai","id":"gpt","name":"GPT"},"thinkingLevel":"high",
            "sessionFile":dir.join("other.jsonl")}),
    );
    assert!(matches!(
        runtime.command(AdapterCommand::ResumeSession {
            external_session_id: ExternalId::new("id", "gone").expect("id"),
            native_root: r"C:\repo".into(),
            model: None,
        }),
        Err(AdapterRuntimeError::SessionNotFound)
    ));
}
