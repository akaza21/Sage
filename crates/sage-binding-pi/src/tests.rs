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

fn failed_response(id: &str, command: &str, error: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "type": "response",
        "id": id,
        "command": command,
        "success": false,
        "error": error
    }))
    .unwrap()
}

fn begin_prompt(translator: &mut PiTranslator, turn: &str) -> String {
    translator
        .begin(Operation::Prompt {
            turn_key: turn.into(),
            message: "Inspect without writing.".into(),
            images: Vec::new(),
        })
        .unwrap()
        .remove(0)
        .command_id
}

fn accept_prompt(translator: &mut PiTranslator, turn: &str) {
    let command_id = begin_prompt(translator, turn);
    assert_eq!(
        translator.ingest(&response(&command_id, "prompt", Value::Null)),
        Ok(vec![AdapterOutput::CommandAccepted { command: "prompt" }])
    );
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
    let update = br#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"blocked"}}"#;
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
        translator.ingest(update),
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
            .ingest(&failed_response(&abort.command_id, "abort", ""))
            .unwrap(),
        vec![AdapterOutput::Error {
            command_id: abort.command_id.clone(),
            code: "command_failed",
            message: None,
        }]
    );
    assert_eq!(
        translator.ingest(update),
        Ok(vec![AdapterOutput::LateIgnored])
    );
}

#[test]
fn id_less_events_require_the_exact_prompt_start_terminal_grammar() {
    let start = br#"{"type":"agent_start"}"#.as_slice();
    let end = br#"{"type":"agent_end","messages":[],"willRetry":false}"#.as_slice();
    let settled = br#"{"type":"agent_settled"}"#.as_slice();
    let out_of_order = Err(AdapterError::EventSequence);
    let mut translator = admitted_translator(19);
    assert_eq!(
        translator.ingest(start),
        Ok(vec![AdapterOutput::LateIgnored])
    );
    for turn in ["turn-old", "turn-new"] {
        let prompt = begin_prompt(&mut translator, turn);
        assert_eq!(translator.ingest(start), out_of_order, "{turn}");
        translator
            .ingest(&response(&prompt, "prompt", Value::Null))
            .unwrap();
        assert_eq!(translator.ingest(end), out_of_order, "{turn}");
        translator.ingest(start).unwrap();
        assert_eq!(translator.ingest(start), out_of_order, "{turn}");
        translator.ingest(end).unwrap();
        assert!(matches!(
            translator.ingest(settled).unwrap().as_slice(),
            [AdapterOutput::TurnTerminal { turn_key, .. }] if turn_key == turn
        ));
    }
}

#[test]
fn a_refused_prompt_keeps_pis_sign_in_command_and_hides_secrets_and_paths() {
    let mut translator = admitted_translator(11);
    let prompt = begin_prompt(&mut translator, "turn-signed-out");
    let refusal = failed_response(
        &prompt,
        "prompt",
        "No API key found. Bearer top-secret\n\nUse /login to log into a provider. See:\n  C:\\fixture-workspace\\docs\\providers.md\n  /home/someone/.pi/agent/models.md",
    );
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
    assert!(
        shown.contains("Use /login to log into a provider"),
        "{shown}"
    );
    assert_eq!(shown, detail);
    let rendered = format!("{output:?}");
    for hidden in ["top-secret", "fixture-workspace", "providers.md", "/home"] {
        assert!(!rendered.contains(hidden), "{hidden} in {rendered}");
    }
}

#[test]
fn malformed_unknown_foreign_and_unsupported_inputs_are_deterministic() {
    let mut translator = PiTranslator::unavailable(6);
    assert_eq!(
        translator.ingest(b"not-json\n"),
        Err(AdapterError::Malformed)
    );
    let oversized = format!(
        r#"{{"type":"future_event","pad":"{}"}}"#,
        "a".repeat(FRAME_BYTES)
    );
    assert_eq!(
        translator.ingest(oversized.as_bytes()),
        Err(AdapterError::Limit("frame bytes"))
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
            previous_inclusive_native_turn_id: None,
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

#[test]
fn zero_characters_pass_in_an_answer_but_not_in_a_tool_name() {
    let mut translator = admitted_translator(21);
    accept_prompt(&mut translator, "turn-zero");
    translator.ingest(br#"{"type":"agent_start"}"#).unwrap();
    assert_eq!(
        translator.ingest(br#"{"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"do\u0000ne"}}"#),
        Ok(vec![AdapterOutput::TextDelta {
            text: "do\0ne".into()
        }])
    );
    assert!(
        translator
            .ingest(br#"{"type":"tool_execution_start","toolCallId":"t","toolName":"re\u0000ad"}"#)
            .is_err()
    );
}
