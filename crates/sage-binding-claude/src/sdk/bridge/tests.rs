use serde_json::{Value, json};

use super::*;
use sage_acp_core::{Mention, Mentions, NativeRpcReply, Prompt};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{CapabilitySnapshotV1, PermissionOptionKind, ToolCategory},
    permissions::PermissionDecision,
    session_control::SessionControl,
    usage::TurnSpendReport,
};

pub(super) use super::fixture::{SESSION, initialized, success};

impl SdkBridge {
    fn recv(&mut self, sdk: Value) -> Inbound {
        self.inbound(&sdk).unwrap()
    }
}

fn caps() -> CapabilitySnapshotV1 {
    crate::sdk::runtime::sdk_capabilities("2.1.332", true, Default::default())
}

fn send_prompt(
    bridge: &mut SdkBridge,
    id: u64,
    prompt: &Prompt,
    capabilities: Option<&CapabilitySnapshotV1>,
    message_id: Option<&str>,
) -> Value {
    bridge
        .outbound(BridgeCommand::Prompt {
            client_request_id: id.to_string(),
            prompt,
            capabilities,
            message_id,
        })
        .unwrap()
}

pub(super) fn prompt(bridge: &mut SdkBridge, id: u64) -> Value {
    send_prompt(
        bridge,
        id,
        &Prompt::new("prompt", "hi").unwrap(),
        None,
        None,
    )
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

fn usage_events(inbound: &Inbound) -> Vec<(u64, Option<u64>)> {
    inbound
        .events
        .iter()
        .filter_map(|event| match event {
            BridgeEvent::Usage { used, size } => Some((*used, *size)),
            _ => None,
        })
        .collect()
}

fn ended(inbound: &Inbound) -> bool {
    turn_end(inbound, 3).is_some()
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
fn a_turn_streams_text_runs_an_approved_tool_and_completes_with_usage() {
    let mut bridge = initialized();
    let user = prompt(&mut bridge, 3);
    let content = json!([{"type":"text","text":"hi"}]);
    assert_eq!(user["message"]["content"], content);
    assert_eq!(user["session_id"], SESSION);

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

    let assistant = bridge.recv(json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"msg_1","content":[
        {"type":"text","text":"Writing"},
        {"type":"tool_use","id":"toolu_1","name":"Write","input":{"file_path":"/w/a.txt","content":"x\n"}}
    ],"usage":cached(2, 4, 100)}}));
    assert_eq!(assistant.events.len(), 1, "streamed text is not repeated");
    let BridgeEvent::ToolStart {
        id, name, input, ..
    } = &assistant.events[0]
    else {
        panic!("expected ToolStart: {:?}", assistant.events);
    };
    let spec = crate::sdk::tools::ToolSpec::from_call(name, input);
    let started = (id.as_str(), spec.category);
    assert_eq!(started, ("toolu_1", ToolCategory::Edit));

    let ask_inbound = bridge.recv(json!({"type":"control_request","request_id":"cli-7","request":{
        "subtype":"can_use_tool","tool_name":"Write","tool_use_id":"toolu_1",
        "input":{"file_path":"/w/a.txt","content":"x\n"},
        "permission_suggestions":[{"type":"setMode","mode":"acceptEdits","destination":"session"}]
    }}));
    let [BridgeEvent::PermissionAsk(ask)] = &ask_inbound.events[..] else {
        panic!("expected PermissionAsk: {:?}", ask_inbound.events);
    };
    assert_eq!(ask.tool_call_id, "toolu_1");
    let kinds: Vec<_> = ask.options.iter().map(|o| o.kind).collect();
    assert_eq!(
        kinds,
        [
            PermissionOptionKind::AllowOnce,
            PermissionOptionKind::AllowAlways,
            PermissionOptionKind::RejectOnce
        ]
    );
    assert_eq!(ask.options[1].id, "allow-always-accept-edits");

    let scope = SafeText::new("scope", "allow-always-accept-edits").unwrap();
    let decision = PermissionDecision::AllowAlways(Some(scope));
    let reply = bridge
        .outbound(BridgeCommand::ResolvePermission {
            wire_id: &ask.wire_id,
            decision: &decision,
        })
        .unwrap();
    let response = &reply["response"];
    assert_eq!(response["request_id"], "cli-7");
    assert_eq!(response["response"]["behavior"], "allow");
    assert_eq!(
        response["response"]["updatedInput"]["file_path"],
        "/w/a.txt"
    );
    assert_eq!(
        response["response"]["updatedPermissions"][0]["mode"],
        "acceptEdits"
    );

    let done = bridge.recv(
        json!({"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":"toolu_1","content":"File created"}
        ]}}),
    );
    assert!(matches!(
        &done.events[..],
        [BridgeEvent::ToolFinish(finish)] if finish.id == "toolu_1" && !finish.failed
    ));

    let result = bridge.recv(
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
        "usage":cached(2, 4, 100),"modelUsage":{"claude-sonnet-5-5":{"contextWindow":200000}}}),
    );
    assert_eq!(usage_events(&result), [(106, Some(200_000))]);
    assert_eq!(turn_end(&result, 3), Some(&TurnOutcome::Completed));
}

#[test]
fn a_rejected_tool_is_denied_and_its_failure_text_is_shown() {
    let mut bridge = prompted();
    bridge.recv(
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m","content":[
        {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"rm -rf build"}}]}}),
    );
    let ask_inbound = bridge.recv(json!({"type":"control_request","request_id":"r1","request":{
        "subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"t1","input":{"command":"rm -rf build"}}}));
    let [BridgeEvent::PermissionAsk(ask)] = &ask_inbound.events[..] else {
        panic!("expected ask");
    };
    assert_eq!(
        ask.options.len(),
        2,
        "no always-allow without suggested rules"
    );
    let reply = bridge
        .outbound(BridgeCommand::ResolvePermission {
            wire_id: &ask.wire_id,
            decision: &PermissionDecision::Deny(None),
        })
        .unwrap();
    assert_eq!(reply["response"]["response"]["behavior"], "deny");
    let failed = bridge.recv(json!({"type":"user","parent_tool_use_id":null,"message":{"content":[
        {"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"Permission denied"}]}]}}));
    assert!(matches!(
        &failed.events[..],
        [BridgeEvent::ToolFinish(finish)]
            if finish.id == "t1" && finish.failed && finish.text.as_deref() == Some("Permission denied")
    ));
}

#[test]
fn an_interrupted_turn_ends_cancelled_even_when_claude_reports_an_error() {
    let mut bridge = prompted();
    let interrupt = bridge.outbound(BridgeCommand::Cancel).unwrap();
    assert_eq!(interrupt["request"]["subtype"], "interrupt");
    assert!(
        bridge
            .recv(success(&interrupt, json!({})))
            .events
            .is_empty()
    );
    let result = bridge.recv(interrupted());
    assert_eq!(turn_end(&result, 3), Some(&TurnOutcome::Cancelled));
}

#[test]
fn a_sign_in_failure_ends_the_turn_with_the_auth_required_error() {
    let mut bridge = prompted();
    let assistant = bridge.recv(json!({"type":"assistant","parent_tool_use_id":null,"error":"authentication_failed",
        "message":{"id":"synthetic","content":[{"type":"text","text":"Not logged in · Please run /login"}]}}));
    assert!(matches!(
        &assistant.events[..],
        [BridgeEvent::Text { text, .. }] if text == "Not logged in · Please run /login"
    ));
    let result = bridge.recv(json!({"type":"result","subtype":"success","is_error":true,"result":"Not logged in","usage":{}}));
    let detail = "Not logged in".into();
    assert_eq!(
        turn_end(&result, 3),
        Some(&TurnOutcome::AuthRequired { detail })
    );
}

fn mentioned(name: &str, text: Option<&str>) -> (std::path::PathBuf, Mentions) {
    let path = std::env::temp_dir().join(name);
    let mention = Mention {
        uri: url::Url::from_file_path(&path).unwrap().to_string(),
        name: name.into(),
        size: 0,
        text: text.map(str::to_owned),
    };
    (path, Mentions(Some([mention].into())))
}

fn prompt_text(p: &Prompt) -> String {
    let user = send_prompt(&mut initialized(), 3, p, Some(&caps()), None);
    user["message"]["content"][1]["text"]
        .as_str()
        .unwrap()
        .to_owned()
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
fn withdrawn_and_outlived_approvals_cancel_their_cards() {
    let mut bridge = prompted();
    let ask = |bridge: &mut SdkBridge, request: &str| {
        let asked = bridge.recv(ls_request(request));
        asked
            .events
            .iter()
            .find_map(|event| match event {
                BridgeEvent::PermissionAsk(a) => Some(a.wire_id.clone()),
                _ => None,
            })
            .expect("PermissionAsk")
    };
    let withdrawal = |wire_id| {
        BridgeEvent::PermissionWithdrawn(Withdrawal {
            wire_id,
            tool_goes_on: false,
        })
    };
    let withdrawn = ask(&mut bridge, "r1");
    let outlived = ask(&mut bridge, "r2");
    let cancel = bridge.recv(json!({"type":"control_cancel_request","request_id":"r1"}));
    assert_eq!(cancel.events, [withdrawal(withdrawn)]);
    let ended = bridge.recv(bare_end());
    let outlived_card = withdrawal(outlived.clone());
    assert!(ended.events.contains(&outlived_card));
    assert!(bridge.permissions.is_empty());
    let late = bridge.outbound(BridgeCommand::ResolvePermission {
        wire_id: &outlived,
        decision: &PermissionDecision::AllowOnce,
    });
    assert_eq!(late, Err(BridgeError::Unsupported));
    let after = bridge.recv(ls_request("r3"));
    assert!(after.started, "an approval with no turn running opens one");
    assert!(after.replies.is_empty());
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
    let hi = Prompt::new("prompt", "hi").unwrap();
    let user = send_prompt(&mut bridge, 3, &hi, None, Some(TURN));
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
    let mut p = Prompt::new("prompt", "see @.env").unwrap();
    p.mentions = mentioned(".env", None).1;
    let text = prompt_text(&p);
    assert!(!text.contains('@'), "{text}");
    assert!(text.contains("Not attached"), "{text}");
}

fn lifecycle(uuid: &str, state: &str) -> Value {
    json!({"type":"command_lifecycle","command_uuid":uuid,"state":state,"uuid":"e1","session_id":SESSION})
}

#[test]
fn a_message_sent_mid_turn_is_queued_and_the_turn_ends_after_it_runs() {
    let mut bridge = prompted();
    let (user, uuid) = bridge.steer(&message("also check the tests")).unwrap();
    assert_eq!(user["type"], "user");
    assert_eq!(user["uuid"], uuid.as_str());
    let content = json!([{"type":"text","text":"also check the tests"}]);
    assert_eq!(user["message"]["content"], content);
    let queued = bridge.recv(lifecycle(&uuid, "queued"));
    assert_eq!(queued.steers, [(uuid.clone(), SteerState::Waiting)]);

    let first = bridge.recv(
        json!({"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":1}}),
    );
    assert!(!ended(&first) && first.events.is_empty());
    bridge.recv(lifecycle(&uuid, "started"));
    let chunk = bridge.recv(text_delta(0, "Checked"));
    assert!(matches!(
        &chunk.events[..],
        [BridgeEvent::Text { text, .. }] if text == "Checked"
    ));
    let last = bridge.recv(
        json!({"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":2}}),
    );
    assert!(ended(&last));
    assert!(last.steers.is_empty());
    assert!(bridge.recv(lifecycle(&uuid, "completed")).events.is_empty());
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

fn cumulative_result(cost: f64, usage: Value, model: Value) -> Value {
    json!({"type": "result", "subtype": "success", "is_error": false, "total_cost_usd": cost,
        "usage": usage, "modelUsage": {"claude-sonnet-4-5": model}})
}

#[test]
fn cumulative_claude_result_cost_and_model_usage_emit_per_turn_deltas() {
    let mut bridge = prompted();
    let first = bridge.recv(cumulative_result(
        0.10,
        cached(100, 50, 0),
        json!({"inputTokens": 100, "outputTokens": 50, "cacheReadInputTokens": 200,
            "cacheCreationInputTokens": 0, "costUSD": 0.10}),
    ));
    let spend_1 = spend(&first, "turn 1 spend");
    assert_eq!(spend_1.cost_micros, Some(100_000));
    assert_eq!(spend_1.input_tokens, 100);
    assert_eq!(spend_1.cache_read_tokens, 200);

    prompt(&mut bridge, 4);
    let second = bridge.recv(cumulative_result(
        0.25,
        cached(120, 70, 0),
        json!({"inputTokens": 260, "outputTokens": 120, "cacheReadInputTokens": 500,
            "cacheCreationInputTokens": 0, "costUSD": 0.25}),
    ));
    let spend_2 = spend(&second, "turn 2 spend");
    assert_eq!(spend_2.cost_micros, Some(150_000));
    assert_eq!(spend_2.input_tokens, 160);
    assert_eq!(spend_2.output_tokens, 70);
    assert_eq!(spend_2.cache_read_tokens, 300);
}

#[test]
fn claude_initialize_degrades_drifted_command_catalog_without_failing_frame() {
    let mut bridge = SdkBridge::new(SESSION.into(), None);
    let sdk = bridge.outbound(BridgeCommand::Initialize).unwrap();
    let reply = json!({
        "commands": "unexpected-shape-from-newer-cli",
        "current_permission_mode": "default",
        "models": [{"value":"sonnet","displayName":"Sonnet","supportsEffort":true,"supportedEffortLevels":["low","high"]}],
    });
    let init = bridge.inbound(&success(&sdk, reply)).unwrap();
    let [BridgeEvent::Initialized { settings, commands }] = &init.events[..] else {
        panic!(
            "expected Initialized despite drifted commands: {:?}",
            init.events
        );
    };
    assert_eq!(settings.mode, "default");
    assert!(commands.is_empty());
}
