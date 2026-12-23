use serde_json::{Value, json};

use super::decode::FRAME_BYTES;
use super::{AdapterError, AdapterOutput, Operation, PiTranslator, TerminalOutcome, ToolOutcome};

fn response(id: &str, command: &str, data: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "type": "response",
        "id": id,
        "command": command,
        "success": true,
        "data": data
    }))
    .unwrap()
}

fn failed_response(id: &str, command: &str, data: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "type": "response",
        "id": id,
        "command": command,
        "success": false,
        "data": data
    }))
    .unwrap()
}

fn accept_prompt(translator: &mut PiTranslator, turn: &str) -> String {
    let outbound = translator
        .begin(Operation::Prompt {
            turn_key: turn.into(),
            message: "Inspect without writing.".into(),
            images: Vec::new(),
        })
        .unwrap()
        .remove(0);
    let outputs = translator
        .ingest(&response(&outbound.command_id, "prompt", Value::Null))
        .unwrap();
    assert_eq!(
        outputs,
        vec![AdapterOutput::CommandAccepted { command: "prompt" }]
    );
    outbound.command_id
}

fn admitted_translator(epoch: u64) -> PiTranslator {
    PiTranslator::fixture_admitted(epoch)
}

#[test]
fn initialization_correlates_state_and_models_in_either_order() {
    let mut translator = PiTranslator::unavailable(7);
    let outbound = translator.begin(Operation::Initialize).unwrap();
    assert_eq!(
        translator.begin(Operation::Initialize),
        Err(AdapterError::InitializationAlreadyActive)
    );
    assert_eq!(outbound.len(), 2);
    for command in &outbound {
        assert!(!command.line.contains(['\r', '\n']));
        assert!(serde_json::from_str::<Value>(&command.line).is_ok());

        assert!(command.line.len() < FRAME_BYTES);
    }
    let models = response(
        &outbound[1].command_id,
        "get_available_models",
        json!({"models":[{"provider":"openai","id":"gpt","name":"GPT"}]}),
    );
    let first = translator.ingest(&models).unwrap();
    assert!(matches!(
        first.as_slice(),
        [
            AdapterOutput::Models(_),
            AdapterOutput::InitializationProgress
        ]
    ));
    let state = response(
        &outbound[0].command_id,
        "get_state",
        json!({"model":{"provider":"openai","id":"gpt"},"sessionFile":"C:\\private\\session.jsonl"}),
    );
    let second = translator.ingest(&state).unwrap();
    assert!(matches!(
        second.as_slice(),
        [AdapterOutput::State(_), AdapterOutput::Initialized]
    ));
    let serialized = format!("{second:?}");
    assert!(!serialized.contains("C:\\private"));
    assert_eq!(translator.begin(Operation::Initialize).unwrap().len(), 2);
}

#[test]
fn captured_pi_1_5_turn_projects_thinking_text_and_tool_without_unknown_events() {
    let mut translator = admitted_translator(9);
    accept_prompt(&mut translator, "turn-capture");
    let capture = include_str!("../../../tests/testdata/acp/pi/captured_session_150.jsonl");
    let mut outputs = Vec::new();
    for line in capture
        .lines()
        .skip_while(|line| !line.contains(r#""type":"agent_start""#))
    {
        outputs.extend(translator.ingest(line.as_bytes()).unwrap());
        if line.contains(r#""type":"agent_settled""#) {
            break;
        }
    }
    let unknown = |output: &AdapterOutput| matches!(output, AdapterOutput::Unsupported { .. });
    assert!(!outputs.iter().any(unknown), "{outputs:?}");
    assert!(outputs.contains(&AdapterOutput::ThoughtDelta {
        text: "Thinking about it.".into(),
    }));
    assert!(outputs.contains(&AdapterOutput::TextDelta {
        text: "I will inspect.".into(),
    }));
    assert!(outputs.iter().any(|output| matches!(
        output,
        AdapterOutput::ToolTerminal {
            outcome: ToolOutcome::Completed,
            ..
        }
    )));
    assert!(matches!(
        outputs.last(),
        Some(AdapterOutput::TurnTerminal {
            outcome: TerminalOutcome::Completed,
            ..
        })
    ));
}

#[test]
fn write_or_shell_observation_blocks_without_normalizing_arguments() {
    let mut translator = admitted_translator(2);
    accept_prompt(&mut translator, "turn-2");
    translator.ingest(br#"{"type":"agent_start"}"#).unwrap();
    let output = translator
        .ingest(
            br#"{"type":"tool_execution_start","toolCallId":"tool-write","toolName":"bash","args":{"command":"rm -rf C:\\Users\\real"}}"#,
        )
        .unwrap();
    assert_eq!(
        output,
        vec![AdapterOutput::AuthorityBlocked {
            external_id: "tool-write".into(),
            tool: "bash".into()
        }]
    );
    assert!(!format!("{output:?}").contains("Users"));

    assert_eq!(
        translator.ingest(br#"{"type":"message_update","delta":"must not pass"}"#),
        Ok(vec![AdapterOutput::LateIgnored])
    );
}

#[test]
fn denial_latch_survives_abort_enqueue_and_response_failures() {
    let partial = json!({"role":"assistant","content":[{"type":"text","text":"blocked"}],
        "api":"openai-responses","provider":"openai","model":"fixture-model","timestamp":0,
        "stopReason":"stop","usage":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,
            "totalTokens":0,"cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}}});
    let update = serde_json::to_vec(&json!({"type":"message_update","message":partial,
        "assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"blocked","partial":partial}})).unwrap();
    let mut translator = admitted_translator(17);
    accept_prompt(&mut translator, "turn-denied-full");
    translator.ingest(br#"{"type":"agent_start"}"#).unwrap();
    for _ in 0..16 {
        translator.begin(Operation::GetState).unwrap();
    }
    let denied = translator
        .ingest(br#"{"type":"tool_execution_start","toolCallId":"tool-write","toolName":"write"}"#)
        .unwrap();
    assert!(matches!(
        denied.as_slice(),
        [AdapterOutput::AuthorityBlocked { .. }]
    ));
    assert_eq!(
        translator.begin(Operation::Abort),
        Err(AdapterError::CommandCapacity)
    );
    assert_eq!(
        translator.ingest(&update),
        Ok(vec![AdapterOutput::LateIgnored])
    );
    translator
        .ingest(br#"{"type":"agent_end","messages":[],"willRetry":false}"#)
        .unwrap();
    assert!(matches!(
        translator
            .ingest(br#"{"type":"agent_settled"}"#)
            .unwrap()
            .as_slice(),
        [AdapterOutput::TurnTerminal {
            outcome: TerminalOutcome::Interrupted,
            ..
        }]
    ));

    let mut translator = admitted_translator(18);
    accept_prompt(&mut translator, "turn-denied-response");
    translator.ingest(br#"{"type":"agent_start"}"#).unwrap();
    translator
        .ingest(br#"{"type":"extension_ui_request","id":"gate-1","method":"confirm","title":"Allow tool?","message":"Allow write?"}"#)
        .unwrap();
    let abort = translator.begin(Operation::Abort).unwrap().remove(0);
    translator.latch_authority_denial();
    assert_eq!(
        translator
            .ingest(&failed_response(&abort.command_id, "abort", Value::Null))
            .unwrap(),
        vec![AdapterOutput::Error {
            command_id: abort.command_id.clone(),
            code: "command_failed",
            message: None,
        }]
    );
    assert_eq!(
        translator.ingest(&update),
        Ok(vec![AdapterOutput::LateIgnored])
    );
}

#[test]
fn id_less_events_require_the_exact_prompt_start_terminal_grammar() {
    let mut translator = admitted_translator(19);
    assert_eq!(
        translator.ingest(br#"{"type":"agent_start"}"#),
        Ok(vec![AdapterOutput::LateIgnored])
    );

    let first = translator
        .begin(Operation::Prompt {
            turn_key: "turn-old".into(),
            message: "read only".into(),
            images: Vec::new(),
        })
        .unwrap()
        .remove(0);
    for event in [
        br#"{"type":"agent_start"}"#.as_slice(),
        br#"{"type":"message_update","delta":"early"}"#.as_slice(),
        br#"{"type":"agent_end"}"#.as_slice(),
    ] {
        assert_eq!(translator.ingest(event), Err(AdapterError::EventSequence));
    }
    translator
        .ingest(&response(&first.command_id, "prompt", Value::Null))
        .unwrap();
    assert_eq!(
        translator.ingest(br#"{"type":"agent_end"}"#),
        Err(AdapterError::EventSequence)
    );
    translator.ingest(br#"{"type":"agent_start"}"#).unwrap();
    assert_eq!(
        translator.ingest(br#"{"type":"agent_start"}"#),
        Err(AdapterError::EventSequence)
    );
    translator.ingest(br#"{"type":"agent_end"}"#).unwrap();
    translator.ingest(br#"{"type":"agent_settled"}"#).unwrap();

    accept_prompt(&mut translator, "turn-new");
    assert_eq!(
        translator.ingest(br#"{"type":"agent_end"}"#),
        Err(AdapterError::EventSequence)
    );
    translator.ingest(br#"{"type":"agent_start"}"#).unwrap();
    translator
        .ingest(br#"{"type":"agent_end","messages":[],"willRetry":false}"#)
        .unwrap();
    assert!(matches!(
        translator.ingest(br#"{"type":"agent_settled"}"#).unwrap().as_slice(),
        [AdapterOutput::TurnTerminal { turn_key, .. }] if turn_key == "turn-new"
    ));
}

#[test]
fn correlated_failures_are_bounded_and_never_expose_provider_payloads() {
    let mut translator = admitted_translator(11);
    let prompt = translator
        .begin(Operation::Prompt {
            turn_key: "turn-failed".into(),
            message: "Read only".into(),
            images: Vec::new(),
        })
        .unwrap()
        .remove(0);

    let refusal = serde_json::to_vec(&json!({
        "type": "response",
        "id": prompt.command_id,
        "command": "prompt",
        "success": false,
        "error": "No API key found. Bearer top-secret C:\\Users\\private\\providers.md",
        "data": {"error": "Bearer top-secret"},
    }))
    .unwrap();
    let output = translator.ingest(&refusal).unwrap();
    let [
        AdapterOutput::Error {
            code: "command_failed",
            message: Some(shown),
            ..
        },
        AdapterOutput::FailureDetail {
            message: Some(detail),
        },
        AdapterOutput::TurnTerminal {
            outcome: TerminalOutcome::Failed,
            ..
        },
    ] = output.as_slice()
    else {
        panic!("{output:?}");
    };
    assert!(shown.starts_with("No API key found."), "{shown}");
    assert_eq!(shown, detail);
    let rendered = format!("{output:?}");
    assert!(!rendered.contains("top-secret"));
    assert!(!rendered.contains("Users"));
}

#[test]
fn pis_sign_in_refusal_keeps_its_login_command_and_hides_its_paths() {
    let mut translator = admitted_translator(11);
    let prompt = translator
        .begin(Operation::Prompt {
            turn_key: "turn-signed-out".into(),
            message: "Reply with ok.".into(),
            images: Vec::new(),
        })
        .unwrap()
        .remove(0);

    let refusal = serde_json::to_vec(&json!({
        "type": "response",
        "id": prompt.command_id,
        "command": "prompt",
        "success": false,
        "error": "No API key found for the selected model.\n\nUse /login to log into a provider via OAuth or API key. See:\n  C:\\fixture-workspace\\home\\AppData\\Roaming\\npm\\node_modules\\@earendil-works\\pi-coding-agent\\docs\\providers.md\n  /home/someone/.pi/agent/models.md",
    }))
    .unwrap();
    let output = translator.ingest(&refusal).unwrap();
    let [
        AdapterOutput::Error {
            message: Some(shown),
            ..
        },
        ..,
    ] = output.as_slice()
    else {
        panic!("{output:?}");
    };
    assert!(
        shown.starts_with(
            "No API key found for the selected model.\n\nUse /login to log into a provider"
        ),
        "{shown}"
    );
    for hidden in ["fixture-workspace", "providers.md", "someone", "/home"] {
        assert!(!shown.contains(hidden), "{hidden} in {shown}");
    }
}

#[test]
fn frame_boundaries_accept_exact_and_reject_plus_one() {
    let prefix = br#"{"type":"future_event","padding":""#;
    let suffix = br#""}"#;
    let mut exact = Vec::with_capacity(FRAME_BYTES);
    exact.extend_from_slice(prefix);
    exact.resize(FRAME_BYTES - suffix.len(), b'a');
    exact.extend_from_slice(suffix);
    let mut translator = PiTranslator::unavailable(14);
    assert_eq!(
        translator.ingest(&exact),
        Ok(vec![AdapterOutput::LateIgnored])
    );
    exact.insert(exact.len() - suffix.len(), b'a');
    assert_eq!(
        translator.ingest(&exact),
        Err(AdapterError::Limit("frame bytes"))
    );
}

#[test]
fn malformed_unknown_foreign_and_unsupported_inputs_are_deterministic() {
    let mut translator = PiTranslator::unavailable(6);
    assert_eq!(
        translator.ingest(b"not-json\n"),
        Err(AdapterError::Malformed)
    );
    assert_eq!(
        translator
            .ingest(br#"{"type":"response","id":"foreign","command":"get_state","success":true}"#),
        Err(AdapterError::Correlation)
    );
    assert_eq!(
        translator.ingest(br#"{"type":"future_event","payload":{"secret":"sk-private"}}"#),
        Ok(vec![AdapterOutput::LateIgnored])
    );
    assert!(matches!(
        translator.begin(Operation::Prompt {
            turn_key: "turn".into(),
            message: "hello".into(),
            images: Vec::new(),
        }),
        Err(AdapterError::LaunchNotAdmitted)
    ));
}

#[test]
fn an_earlier_answer_is_forked_when_pi_kept_fewer_messages_than_sage() {
    use crate::test_support::{answer, deliver, saved_chat};
    use sage_acp_core::HarnessAdapter as _;
    use sage_acp_protocol::contract::SageTurnId;
    use sage_acp_protocol::session_control::{ConversationTarget, SessionControl};
    use sha2::{Digest as _, Sha256};

    let forked = |texts: &[&str]| {
        let mut chat = saved_chat();
        let target = ConversationTarget {
            turn_id: SageTurnId::parse(uuid::Uuid::new_v4().to_string()).unwrap(),
            native_turn_id: None,
            inclusive_native_turn_id: None,
            following_messages: 3,
            prompt_digest: Some(Sha256::digest("second").into()),
        };
        let fork = chat
            .runtime
            .session_control(&SessionControl::ForkAt { target })
            .unwrap();
        let ask = deliver(&mut chat.runtime, fork);
        let messages: Vec<_> = (texts.iter().enumerate())
            .map(|(at, text)| json!({"entryId": format!("e{at}"), "text": text}))
            .collect();
        answer(&mut chat, &ask, json!({"messages": messages})).map(|next| next["entryId"].clone())
    };
    assert_eq!(forked(&["first", "second", "third"]), Some(json!("e1")));
    assert_eq!(forked(&["second", "second", "third"]), None);
    assert_eq!(forked(&["second", "a", "b", "c", "d"]), None);
}
