use serde_json::{Value, json};

use super::*;
use sage_acp_core::{Mention, Mentions, NativeRpcReply, Prompt};
use sage_acp_protocol::{
    permissions::PermissionDecision, session_control::SessionControl, usage::TurnSpendReport,
};

use super::fixture::{SESSION, initialized, success};

impl SdkBridge {
    fn recv(&mut self, sdk: Value) -> Inbound {
        self.inbound(&sdk).unwrap()
    }
}

fn send_prompt(
    bridge: &mut SdkBridge,
    id: u64,
    prompt: &Prompt,
    message_id: Option<&str>,
) -> Value {
    bridge
        .outbound(BridgeCommand::Prompt {
            client_request_id: id.to_string(),
            prompt,
            capabilities: None,
            message_id,
        })
        .unwrap()
}

fn prompt(bridge: &mut SdkBridge, id: u64) -> Value {
    send_prompt(bridge, id, &message("hi"), None)
}

fn message(text: &str) -> Prompt {
    Prompt::new("prompt", text).unwrap()
}

fn prompted() -> SdkBridge {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    bridge
}

fn turn_end(inbound: &Inbound, id: u64) -> Option<&TurnOutcome> {
    let target = id.to_string();
    inbound.events.iter().find_map(|event| match event {
        BridgeEvent::TurnEnd {
            client_request_id,
            outcome,
        } if *client_request_id == target => Some(outcome),
        _ => None,
    })
}

fn bare_end() -> Value {
    json!({"type":"result","subtype":"success","is_error":false})
}

fn interrupted() -> Value {
    json!({"type":"result","subtype":"error_during_execution","is_error":true,"usage":{}})
}

fn cached(input: u64, output: u64, cached: u64) -> Value {
    json!({"input_tokens":input,"output_tokens":output,"cache_read_input_tokens":cached,"cache_creation_input_tokens":0})
}

fn refused(request: &Value, error: &str) -> Value {
    json!({"type":"control_response","response":{"subtype":"error",
        "request_id":request["request_id"],"error":error}})
}

fn text_delta(index: u64, text: &str) -> Value {
    json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":index,"delta":{"type":"text_delta","text":text}}})
}

fn control_refused(native: &Option<NativeRpcReply>, expected: &str) -> bool {
    matches!(native, Some(NativeRpcReply::ControlRefused(Some(text))) if text.as_str() == expected)
}

fn spend<'a>(inbound: &'a Inbound, expected: &str) -> &'a TurnSpendReport {
    inbound
        .events
        .iter()
        .find_map(|event| match event {
            BridgeEvent::TurnSpend(spend) => Some(spend),
            _ => None,
        })
        .expect(expected)
}

#[test]
fn streamed_text_is_not_repeated_and_the_turn_ends_with_its_usage() {
    let mut bridge = prompted();
    bridge.recv(json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":"msg_1"}}}));
    let chunk = bridge.recv(text_delta(0, "Writing"));
    assert_eq!(
        chunk.events,
        [BridgeEvent::Text {
            item_id: Some("msg_1:0".into()),
            text: "Writing".into(),
            complete: false,
        }]
    );
    let whole = bridge.recv(
        json!({"type":"assistant","parent_tool_use_id":null,"message":{
        "id":"msg_1","content":[{"type":"text","text":"Writing"}],"usage":cached(2, 4, 100)}}),
    );
    assert!(whole.events.is_empty(), "{:?}", whole.events);
    let result = bridge.recv(
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
        "usage":cached(2, 4, 100),"modelUsage":{"claude-sonnet-5-5":{"contextWindow":200000}}}),
    );
    assert!(result.events.contains(&BridgeEvent::Usage {
        used: 106,
        size: Some(200_000),
    }));
    assert_eq!(turn_end(&result, 3), Some(&TurnOutcome::Completed));
}

#[test]
fn bypass_permissions_mode_is_offered_for_runtime_switch_in_sdk() {
    let mut bridge = initialized();
    let frame = bridge
        .outbound(BridgeCommand::SetMode("bypassPermissions"))
        .expect("bypassPermissions accepted on runtime SetMode");
    assert_eq!(frame["request"]["subtype"], "set_permission_mode");
    assert_eq!(frame["request"]["mode"], "bypassPermissions");
    let dont_ask = bridge.outbound(BridgeCommand::SetMode("dontAsk"));
    assert_eq!(dont_ask, Err(BridgeError::Unsupported));
}

fn ls_request(request_id: &str) -> Value {
    json!({"type":"control_request","request_id":request_id,"request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}})
}

#[test]
fn an_approval_outlived_by_its_turn_takes_no_answer_and_a_new_one_opens_a_turn() {
    let mut bridge = prompted();
    let asked = bridge.recv(ls_request("r1"));
    let [.., BridgeEvent::PermissionAsk(ask)] = &asked.events[..] else {
        panic!("expected PermissionAsk: {:?}", asked.events);
    };
    bridge.recv(bare_end());
    let late = bridge.outbound(BridgeCommand::ResolvePermission {
        wire_id: &ask.wire_id,
        decision: &PermissionDecision::AllowOnce,
    });
    assert_eq!(late, Err(BridgeError::Unsupported));
    let after = bridge.recv(ls_request("r2"));
    assert!(after.started && after.replies.is_empty());
    assert!(matches!(
        &after.events[..],
        [BridgeEvent::ToolStart { .. }, BridgeEvent::PermissionAsk(_)]
    ));
}

#[test]
fn a_cli_that_starts_outside_the_picker_modes_fails_initialize() {
    let mut bridge = SdkBridge::new(SESSION.into(), None);
    let sdk = bridge.outbound(BridgeCommand::Initialize).unwrap();
    let mode = json!({"current_permission_mode":"bypassPermissions"});
    let inbound = bridge.recv(success(&sdk, mode));
    assert!(matches!(
        &inbound.events[..],
        [BridgeEvent::PendingFailed { pending: FailedPending::Initialize, message }]
            if message.contains("permission mode")
    ));
}

#[test]
fn a_turn_is_undone_by_rewinding_to_its_message_and_a_task_is_stopped_by_id() {
    const TURN: &str = "turn-6f9619ff-8b86-4011-b42d-00cf4fc964ff";
    const MESSAGE: &str = "6f9619ff-8b86-4011-b42d-00cf4fc964ff";
    let mut bridge = initialized();
    let user = send_prompt(&mut bridge, 3, &message("hi"), Some(TURN));
    assert_eq!(user["uuid"], MESSAGE);
    let turn_id = sage_acp_protocol::contract::SageTurnId::parse(TURN).unwrap();
    let undo = SessionControl::UndoTurn { turn_id };
    let rewind = bridge.session_control(&undo).unwrap();
    assert_eq!(rewind["request"]["subtype"], "rewind_files");
    assert_eq!(rewind["request"]["user_message_id"], MESSAGE);
    assert!(bridge.controlling());
    assert_eq!(bridge.session_control(&undo), Err(BridgeError::Capacity));
    let changed = json!({"canRewind":true,"filesChanged":["a.rs","b.rs"]});
    let done = bridge.recv(success(&rewind, changed));
    assert!(
        matches!(&done.native, Some(NativeRpcReply::Controlled(Some(text))) if text.as_str() == "Restored 2 files")
    );
    assert!(!bridge.controlling());
    let rewind = bridge.session_control(&undo).unwrap();
    let missing = "No file checkpoint found for this message.";
    let refusal = bridge.recv(success(&rewind, json!({"canRewind":false,"error":missing})));
    assert!(control_refused(&refusal.native, missing));
    let activity_id =
        sage_acp_protocol::intent::ExternalId::new("activityId", "task:task-7").unwrap();
    let stop = bridge
        .session_control(&SessionControl::StopActivity { activity_id })
        .unwrap();
    let expected = json!({"subtype":"stop_task","task_id":"task-7"});
    assert_eq!(stop["request"], expected);
    let failed = bridge.recv(refused(&stop, "No task with that id"));
    assert!(failed.events.is_empty());
    assert!(control_refused(&failed.native, "No task with that id"));
    let turn_id = sage_acp_protocol::contract::SageTurnId::parse("turn-legacy").unwrap();
    let legacy = bridge.session_control(&SessionControl::UndoTurn { turn_id });
    assert_eq!(legacy, Err(BridgeError::Unsupported));
}

#[test]
fn a_mentioned_credential_file_is_named_but_not_handed_to_claude_code() {
    let path = std::env::temp_dir().join(".env");
    let mention = Mention {
        uri: url::Url::from_file_path(&path).unwrap().to_string(),
        name: ".env".into(),
        size: 0,
        text: None,
    };
    let mut prompt = message("see @.env");
    prompt.mentions = Mentions(Some([mention].into()));
    let user = send_prompt(&mut initialized(), 3, &prompt, None);
    let text = user["message"]["content"][1]["text"].as_str().unwrap();
    assert!(!text.contains('@'), "{text}");
    assert!(text.contains("Not attached"), "{text}");
}

#[test]
fn quitting_sends_the_whole_stop_without_waiting_for_answers() {
    let mut bridge = prompted();
    bridge.steer(&message("one")).unwrap();
    bridge.steer(&message("two")).unwrap();
    for step in ["cancel_async_message", "cancel_async_message", "interrupt"] {
        let sent = bridge.outbound(BridgeCommand::Cancel).unwrap();
        assert_eq!(sent["request"]["subtype"], step);
        assert_eq!(bridge.stop_unfinished(), step != "interrupt");
    }
}

#[test]
fn stopping_withdraws_waiting_messages_before_interrupting() {
    let mut bridge = prompted();
    let (_, first) = bridge.steer(&message("one")).unwrap();
    let (_, second) = bridge.steer(&message("two")).unwrap();
    let cancel = bridge.outbound(BridgeCommand::Cancel).unwrap();
    let withdraw = |uuid: &str| json!({"subtype":"cancel_async_message","message_uuid":uuid});
    assert_eq!(cancel["request"], withdraw(&first));
    assert!(
        bridge.steer(&message("three")).is_err(),
        "nothing joins a stopping turn"
    );
    let next = bridge.recv(success(&cancel, json!({"cancelled":true})));
    assert_eq!(next.steers, [(first, SteerState::Dropped)]);
    assert_eq!(next.replies[0]["request"], withdraw(&second));
    let next = bridge.recv(refused(&next.replies[0], "not queued"));
    assert_eq!(next.steers, [(second, SteerState::Dropped)]);
    let interrupt = &next.replies[0];
    assert_eq!(interrupt["request"]["subtype"], "interrupt");
    bridge.recv(success(interrupt, json!({"still_queued":[]})));
    let result = bridge.recv(interrupted());
    assert_eq!(turn_end(&result, 3), Some(&TurnOutcome::Cancelled));
}

#[test]
fn a_fork_answers_once_claude_code_replies_and_never_mid_turn() {
    const REPLY: &str = "1c8e7d9f-4d2b-4a8f-8b62-3a7e9d2f5ca1";
    let config = sage_test_support::temp_dir::TestTempDir::new("sage-sdk-fork");
    let project = config.join("projects").join("-w");
    std::fs::create_dir_all(&project).unwrap();
    let mut bridge = initialized();
    let sdk = bridge.fork(Some(config.to_path_buf())).unwrap();
    assert_eq!(sdk["request"]["subtype"], "get_settings");
    assert!(bridge.controlling());
    std::fs::write(
        project.join(format!("{SESSION}.jsonl")),
        json!({"type":"assistant","uuid":REPLY,"isSidechain":false}).to_string(),
    )
    .unwrap();
    let reply = bridge.recv(success(&sdk, json!({})));
    let Some(NativeRpcReply::Forked(id)) = reply.native else {
        panic!("forked: {:?}", reply.native);
    };
    let fork = crate::sdk::fork::Fork::parse(id.as_str()).unwrap();
    assert_eq!((fork.source.as_str(), fork.at.as_str()), (SESSION, REPLY));
    let sdk = bridge.fork(None).unwrap();
    let reply = bridge.recv(success(&sdk, json!({})));
    assert_eq!(reply.native, Some(NativeRpcReply::Rejected));
    let sdk = bridge.fork(Some(config.to_path_buf())).unwrap();
    let reply = bridge.recv(refused(&sdk, "gone"));
    assert_eq!(reply.native, Some(NativeRpcReply::Rejected));
    prompt(&mut bridge, 3);
    assert!(bridge.fork(None).is_err());
}

#[test]
fn a_restore_answered_without_a_file_list_does_not_count_as_zero_files() {
    use sage_acp_protocol::{contract::SageTurnId, session_control::ConversationTarget};
    let turn_id = SageTurnId::parse("turn-6f9619ff-8b86-4011-b42d-00cf4fc964ff").unwrap();
    let control = SessionControl::RewindFiles {
        target: ConversationTarget {
            turn_id,
            native_turn_id: None,
            inclusive_native_turn_id: None,
            previous_inclusive_native_turn_id: None,
            following_messages: 0,
            prompt_digest: None,
        },
        dry_run: false,
    };
    let mut bridge = initialized();
    for (reply, expected) in [
        (json!({"canRewind":true}), NativeRpcReply::Controlled(None)),
        (json!({}), NativeRpcReply::Rejected),
    ] {
        let restore = bridge.session_control(&control).unwrap();
        let answered = bridge.recv(success(&restore, reply));
        assert_eq!(answered.native, Some(expected));
    }
}

fn cumulative_result(cost: f64, model: Value) -> Value {
    json!({"type": "result", "subtype": "success", "is_error": false, "total_cost_usd": cost,
        "usage": {}, "modelUsage": {"claude-sonnet-4-5": model}})
}

#[test]
fn each_turn_reports_only_its_own_share_of_the_running_cost_and_tokens() {
    let mut bridge = prompted();
    let first = bridge.recv(cumulative_result(
        0.10,
        json!({"inputTokens": 100, "outputTokens": 50, "cacheReadInputTokens": 200}),
    ));
    let first = spend(&first, "turn 1 spend");
    assert_eq!(first.cost_micros, Some(100_000));
    assert_eq!((first.input_tokens, first.cache_read_tokens), (100, 200));

    prompt(&mut bridge, 4);
    let second = bridge.recv(cumulative_result(
        0.25,
        json!({"inputTokens": 260, "outputTokens": 120, "cacheReadInputTokens": 500}),
    ));
    let second = spend(&second, "turn 2 spend");
    assert_eq!(second.cost_micros, Some(150_000));
    assert_eq!((second.input_tokens, second.output_tokens), (160, 70));
    assert_eq!(second.cache_read_tokens, 300);
}

#[test]
fn a_command_catalog_in_an_unknown_shape_does_not_stop_the_start() {
    let mut bridge = SdkBridge::new(SESSION.into(), None);
    let sdk = bridge.outbound(BridgeCommand::Initialize).unwrap();
    let reply = json!({"commands":"unexpected","current_permission_mode":"default"});
    let init = bridge.recv(success(&sdk, reply));
    assert!(matches!(
        &init.events[..],
        [BridgeEvent::Initialized { commands, .. }] if commands.is_empty()
    ));
}
