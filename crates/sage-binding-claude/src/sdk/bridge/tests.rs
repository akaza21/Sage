use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::*;
use sage_acp_core::{Mention, Mentions, NativeRpcReply, Prompt, Resource, Resources};
use sage_acp_protocol::{
    contract::{RequiredText, SafeText},
    intent::{
        CapabilitySnapshotV1, NormalizedPlanState, PermissionOptionKind, ToolCategory,
        session_event::{SessionActivity, SessionActivityState, SessionScopedEvent},
    },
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

fn finished() -> Value {
    json!({"type":"result","subtype":"success","is_error":false,"usage":{}})
}

fn bare_end() -> Value {
    json!({"type":"result","subtype":"success","is_error":false})
}

fn interrupted() -> Value {
    json!({"type":"result","subtype":"error_during_execution","is_error":true,"usage":{}})
}

fn end_turn(usage: Value) -> Value {
    json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
        "usage":usage,"modelUsage":{"claude-opus-5-5":{"contextWindow":1_000_000}}})
}

fn call(id: &str, usage: Value) -> Value {
    json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":id,"content":[],"usage":usage}})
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

fn status(fields: Value) -> Value {
    let mut frame = json!({"type":"system","subtype":"status"});
    for (key, value) in fields.as_object().unwrap() {
        frame[key] = value.clone();
    }
    frame
}

fn one_activity(session: &[SessionScopedEvent]) -> &SessionActivity {
    let [SessionScopedEvent::Activity(row)] = session else {
        panic!("{session:?}")
    };
    row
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
    let BridgeEvent::ToolStart { id, name, input } = &assistant.events[0] else {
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
        [BridgeEvent::ToolFinish { id, failed: false, .. }] if id == "toolu_1"
    ));

    let result = bridge.recv(
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
        "usage":cached(2, 4, 100),"modelUsage":{"claude-sonnet-5-5":{"contextWindow":200000}}}),
    );
    assert_eq!(usage_events(&result), [(106, Some(200_000))]);
    assert_eq!(turn_end(&result, 3), Some(&TurnOutcome::Completed));
}

#[test]
fn the_context_reported_is_the_last_main_thread_call_not_the_turns_summed_spend() {
    let mut bridge = prompted();
    for (input, cached_tokens, output) in [(10, 40_000, 300), (5, 41_000, 120)] {
        bridge.recv(call("m", cached(input, output, cached_tokens)));
    }
    bridge.recv(call(
        "synthetic",
        json!({"input_tokens":0,"output_tokens":0}),
    ));
    let result = bridge.recv(end_turn(cached(15, 420, 81_000)));
    assert_eq!(usage_events(&result), [(41_125, Some(1_000_000))]);

    prompt(&mut bridge, 4);
    bridge.recv(json!({"type":"system","subtype":"compact_boundary",
        "compact_metadata":{"trigger":"manual","pre_tokens":41_125,"post_tokens":3_200}}));
    let compacted = bridge.recv(end_turn(json!({"input_tokens":0,"output_tokens":0})));
    assert_eq!(usage_events(&compacted), [(3_200, Some(1_000_000))]);
}

#[test]
fn no_context_is_reported_before_any_model_call_states_one() {
    let mut bridge = prompted();
    let result = bridge.recv(end_turn(json!({"input_tokens":0,"output_tokens":0})));
    assert!(usage_events(&result).is_empty());
}

#[test]
fn a_compaction_without_its_compacted_size_clears_the_context_until_a_model_call_states_it() {
    let mut bridge = prompted();
    let boundary = |trigger: &str, pre_tokens: u64| {
        json!({"type":"system","subtype":"compact_boundary",
            "compact_metadata":{"trigger":trigger,"pre_tokens":pre_tokens}})
    };
    bridge.recv(call("m", cached(5, 120, 190_000)));
    bridge.recv(end_turn(json!({})));

    prompt(&mut bridge, 4);
    let compacted = bridge.recv(boundary("auto", 190_125));
    assert_eq!(usage_events(&compacted), [(0, Some(1_000_000))]);
    let failed = bridge.recv(
        json!({"type":"result","subtype":"error_during_execution","is_error":true,
        "usage":{},"modelUsage":{"claude-opus-5-5":{"contextWindow":1_000_000}}}),
    );
    assert!(usage_events(&failed).is_empty());
    let outcome = turn_end(&failed, 4);
    assert!(matches!(outcome, Some(TurnOutcome::Failed { .. })));

    prompt(&mut bridge, 5);
    let compacted = bridge.recv(boundary("manual", 3_000));
    assert_eq!(usage_events(&compacted), [(0, Some(1_000_000))]);
    let interrupt = bridge.outbound(BridgeCommand::Cancel).unwrap();
    bridge.recv(success(&interrupt, json!({})));
    let cancelled = bridge.recv(interrupted());
    assert!(usage_events(&cancelled).is_empty());
    assert_eq!(turn_end(&cancelled, 5), Some(&TurnOutcome::Cancelled));

    prompt(&mut bridge, 6);
    bridge.recv(call("m2", cached(3_000, 200, 0)));
    let result = bridge.recv(end_turn(json!({})));
    assert_eq!(usage_events(&result), [(3_200, Some(1_000_000))]);
}

#[test]
fn token_counts_too_large_to_add_up_are_reported_as_unknown() {
    let mut bridge = prompted();
    let counted = json!({"input_tokens":5,"output_tokens":120,"cache_read_input_tokens":41_000});
    assert!(usage_events(&bridge.recv(call("m", counted))).is_empty());
    let overflowed = json!({"input_tokens":u64::MAX,"output_tokens":0,"cache_read_input_tokens":1});
    assert_eq!(
        usage_events(&bridge.recv(call("m", overflowed))),
        [(0, None)]
    );
    let result = bridge.recv(end_turn(json!({"input_tokens":u64::MAX,"output_tokens":1})));
    assert!(usage_events(&result).is_empty());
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
        [BridgeEvent::ToolFinish { id, failed: true, text: Some(msg), .. }]
            if id == "t1" && msg == "Permission denied"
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

#[test]
fn todo_write_replaces_the_plan_instead_of_adding_a_tool_row() {
    let mut bridge = prompted();
    let plan = bridge.recv(json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m","content":[
        {"type":"tool_use","id":"t","name":"TodoWrite","input":{"todos":[{"content":"Ship","activeForm":"Shipping","status":"in_progress"}]}}]}}));
    let [BridgeEvent::Plan(entries)] = &plan.events[..] else {
        panic!("expected Plan: {:?}", plan.events);
    };
    assert_eq!(entries[0].label.as_str(), "Shipping");
    assert_eq!(entries[0].state, NormalizedPlanState::InProgress);
    let result = bridge.recv(json!({"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"ok"}]}}));
    assert!(result.events.is_empty());
}

#[test]
fn effort_changes_apply_as_a_flag_setting_and_echo_the_config() {
    let mut bridge = initialized();
    let set_effort = |value| BridgeCommand::SetConfig {
        config_id: "effort",
        value,
    };
    let sdk = bridge.outbound(set_effort("high")).unwrap();
    assert_eq!(
        sdk["request"],
        json!({"subtype":"apply_flag_settings","settings":{"effortLevel":"high"}})
    );
    let updated = bridge.recv(success(&sdk, json!({})));
    let [BridgeEvent::ConfigUpdated(settings)] = &updated.events[..] else {
        panic!("expected ConfigUpdated: {:?}", updated.events);
    };
    assert_eq!(settings.effort, "high");
    let turbo = bridge.outbound(set_effort("turbo"));
    assert_eq!(turbo, Err(BridgeError::Unsupported));
}

#[test]
fn subagent_traffic_and_unserved_control_requests_stay_out_of_the_parent_transcript() {
    let mut bridge = prompted();
    let nested = bridge.recv(json!({"type":"stream_event","parent_tool_use_id":"toolu_task","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"inner"}}}));
    assert_eq!(nested, Inbound::default());
    let hook = bridge.recv(json!({"type":"control_request","request_id":"h1","request":{"subtype":"hook_callback","callback_id":"x"}}));
    assert!(hook.events.is_empty());
    assert_eq!(hook.replies[0]["response"]["subtype"], "error");
    assert_eq!(hook.replies[0]["response"]["request_id"], "h1");
}

#[test]
fn attachments_become_text_image_and_document_content() {
    let mut bridge = initialized();
    let caps = caps();
    let resource = |name: &str, bytes: Vec<u8>| Resource {
        id: "a".into(),
        name: name.into(),
        bytes,
    };
    let decoded = |base64: &str| STANDARD.decode(base64).unwrap();
    let mut p = Prompt::new("prompt", "see").unwrap();
    p.resources = Resources(Arc::new(vec![
        resource("notes.md", b"# Notes".to_vec()),
        resource("shot.png", decoded("iVBORw0KGgoAAAANSUhEUg==")),
        resource("spec.pdf", decoded("JVBERi0xLjcKJeLjz9MK")),
        resource("bundle.zip", decoded("UEsDBBQAAAAIAGFiY2RlZg==")),
    ]));
    let user = send_prompt(&mut bridge, 3, &p, Some(&caps), None);
    let content = &user["message"]["content"];
    assert_eq!(
        content[1]["text"],
        "<context ref=\"sage-attachment:///a/notes.md\">\n# Notes\n</context>"
    );
    assert_eq!(
        content[2],
        json!({"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgoAAAANSUhEUg=="}})
    );
    assert_eq!(content[3]["type"], "document");
    assert_eq!(content[3]["source"]["media_type"], "application/pdf");
    assert_eq!(content[4]["type"], "text");
    assert!(content[4]["text"].as_str().unwrap().contains("bundle.zip"));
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
fn a_linked_file_becomes_a_mention_claude_code_reads() {
    let mut p = Prompt::new("prompt", "see @\"my notes.md\"").unwrap();
    let (path, mentions) = mentioned("my notes.md", None);
    p.mentions = mentions;
    assert_eq!(prompt_text(&p), format!("@\"{}\"", path.display()));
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

#[test]
fn a_mode_claude_code_switches_to_itself_reaches_the_picker_once() {
    let mut bridge = initialized();
    let mode = |mode: &str| status(json!({"status":null,"permissionMode":mode}));
    let updated = bridge.recv(mode("acceptEdits"));
    let expected = [BridgeEvent::ModeUpdated("acceptEdits".into())];
    assert_eq!(updated.events, expected);
    assert!(bridge.recv(mode("acceptEdits")).events.is_empty());
    assert!(bridge.recv(mode("dontAsk")).events.is_empty());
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
    let withdrawn = ask(&mut bridge, "r1");
    let outlived = ask(&mut bridge, "r2");
    let cancel = bridge.recv(json!({"type":"control_cancel_request","request_id":"r1"}));
    assert_eq!(cancel.events, [BridgeEvent::PermissionWithdrawn(withdrawn)]);
    let ended = bridge.recv(bare_end());
    let outlived_card = BridgeEvent::PermissionWithdrawn(outlived.clone());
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
fn an_approval_before_its_tool_use_shows_one_row() {
    let mut bridge = prompted();
    bridge.recv(json!({"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"t1","input":{"command":"ls"}}}));
    let assistant = bridge.recv(json!({"type":"assistant","message":{"id":"m","content":[
        {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}));
    assert!(assistant.events.is_empty());
}

#[test]
fn an_interrupt_claude_code_never_received_does_not_cancel_the_turn() {
    let mut bridge = prompted();
    let interrupt = bridge.outbound(BridgeCommand::Cancel).unwrap();
    bridge.undo(&SdkBridge::sent(&interrupt).unwrap());
    let ended = bridge.recv(bare_end());
    assert_eq!(turn_end(&ended, 3), Some(&TurnOutcome::Completed));
}

#[test]
fn a_reply_too_large_to_read_fails_its_request() {
    let mut bridge = SdkBridge::new(SESSION.into(), None);
    let sdk = bridge.outbound(BridgeCommand::Initialize).unwrap();
    let kept = SdkBridge::essentials(&success(&sdk, json!({"commands": []}))).unwrap();
    let inbound = bridge.recv(kept);
    assert!(matches!(
        &inbound.events[..],
        [BridgeEvent::PendingFailed {
            pending: FailedPending::Initialize,
            ..
        }]
    ));
}

#[test]
fn questions_are_declined_so_claude_asks_in_its_reply() {
    let mut bridge = prompted();
    let asked = bridge.recv(json!({"type":"control_request","request_id":"q1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[]}}}));
    assert!(asked.events.is_empty());
    assert_eq!(asked.replies[0]["response"]["response"]["behavior"], "deny");
}

#[test]
fn a_turn_ends_tool_rows_claude_code_never_finished_as_failed() {
    let mut bridge = prompted();
    bridge.recv(json!({"type":"assistant","message":{"id":"m","content":[
        {"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/w/big.png"}}]}}));
    let ended = bridge.recv(bare_end());
    assert!(ended.events.iter().any(|e| matches!(
        e,
        BridgeEvent::ToolFinish { id, failed: true, .. } if id == "t1"
    )));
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
fn claude_codes_status_messages_become_notices_and_activities() {
    let mut bridge = prompted();
    let state = |inbound: &Inbound| match &inbound.session[..] {
        [SessionScopedEvent::Activity(activity)] => {
            (activity.kind.as_str().to_owned(), activity.state)
        }
        other => panic!("one activity: {other:?}"),
    };
    let compacting = bridge.recv(status(json!({"status":"compacting"})));
    let running = ("compaction".into(), SessionActivityState::Running);
    assert_eq!(state(&compacting), running);
    let done = bridge.recv(status(json!({"status":null,"compact_result":"success"})));
    let completed = ("compaction".into(), SessionActivityState::Completed);
    assert_eq!(state(&done), completed);
    let boundary = bridge.recv(json!({"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"auto","pre_tokens":9000,"post_tokens":1200}}));
    let [SessionScopedEvent::Activity(compact)] = &boundary.session[..] else {
        panic!("compaction activity expected, got {:?}", boundary.session)
    };
    assert_eq!(compact.kind.as_str(), "compaction");
    assert_eq!(compact.label.as_str(), "Context compacted");
    assert_eq!(compact.state, SessionActivityState::Completed);
    let progress = compact.progress.as_ref();
    assert!(progress.is_some_and(|p| p.as_str().contains("9000") && p.as_str().contains("1200")));

    let task = bridge.recv(json!({"type":"system","subtype":"task_started","task_id":"b1","description":"Run the test suite"}));
    let running = ("backgroundTask".into(), SessionActivityState::Running);
    assert_eq!(state(&task), running);
    let finished = bridge.recv(json!({"type":"system","subtype":"task_notification","task_id":"b1","status":"completed","output_file":"/tmp/x","summary":"All tests passed"}));
    let completed = ("backgroundTask".into(), SessionActivityState::Completed);
    assert_eq!(state(&finished), completed);

    let limit = bridge.recv(json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","rateLimitType":"five_hour","utilization":0.91}}));
    let [SessionScopedEvent::Notice(notice)] = &limit.session[..] else {
        panic!("notice")
    };
    assert!(notice.text.as_str().contains("5-hour limit (91% used)"));
    let quiet =
        bridge.recv(json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}));
    assert!(quiet.session.is_empty());

    bridge.recv(json!({"type":"system","subtype":"api_retry","attempt":2,"max_retries":10,"retry_delay_ms":500,"error_status":529,"error":"overloaded"}));
    let ended = bridge.recv(bare_end());
    let retried = ("retry".into(), SessionActivityState::Completed);
    assert_eq!(state(&ended), retried);
}

#[test]
fn a_tasks_last_report_ends_it_and_one_for_an_unknown_task_is_ignored() {
    let mut bridge = prompted();
    let unknown = bridge.recv(
        json!({"type":"system","subtype":"task_notification","task_id":"gone",
        "status":"completed","output_file":"","summary":"Done"}),
    );
    assert!(unknown.session.is_empty(), "{:?}", unknown.session);
    bridge.recv(
        json!({"type":"system","subtype":"task_started","task_id":"b1",
        "description":"Serve the docs","is_backgrounded":true}),
    );
    let ended = bridge.recv(
        json!({"type":"system","subtype":"task_notification","task_id":"b1",
        "output_file":"","summary":"Exited"}),
    );
    assert_eq!(
        one_activity(&ended.session).state,
        SessionActivityState::Completed
    );
}

#[test]
fn many_foreground_tasks_do_not_make_a_running_background_task_forgotten() {
    let mut bridge = prompted();
    let mut feed = |frame: Value| bridge.recv(frame).session;
    feed(
        json!({"type":"system","subtype":"task_started","task_id":"b1",
        "description":"Serve the docs","is_backgrounded":true}),
    );
    for n in 0..80 {
        feed(
            json!({"type":"system","subtype":"task_started","task_id":format!("f{n}"),
            "description":"Run the build","is_backgrounded":false}),
        );
    }
    let ended = feed(
        json!({"type":"system","subtype":"task_notification","task_id":"b1",
        "status":"completed","output_file":"","summary":"Exited"}),
    );
    assert_eq!(one_activity(&ended).state, SessionActivityState::Completed);
}

#[test]
fn only_tasks_running_in_the_background_become_activities() {
    let mut bridge = prompted();
    let mut feed = |frame: Value| bridge.recv(frame).session;
    let started = feed(
        json!({"type":"system","subtype":"task_started","task_id":"f1","tool_use_id":"toolu_f",
        "description":"Run the build","task_type":"local_bash","is_backgrounded":false}),
    );
    let ended = feed(
        json!({"type":"system","subtype":"task_notification","task_id":"f1","tool_use_id":"toolu_f",
        "status":"completed","output_file":"","summary":"Build passed"}),
    );
    assert!(
        started.is_empty() && ended.is_empty(),
        "{started:?} {ended:?}"
    );

    let background = feed(
        json!({"type":"system","subtype":"task_started","task_id":"b2","tool_use_id":"toolu_b",
        "description":"Serve the docs","task_type":"local_bash","is_backgrounded":true}),
    );
    let row = one_activity(&background);
    let shown = (
        row.kind.as_str(),
        row.label.as_str(),
        row.state,
        row.stoppable,
    );
    let expected = (
        "backgroundTask",
        "Serve the docs",
        SessionActivityState::Running,
        true,
    );
    assert_eq!(shown, expected);

    feed(
        json!({"type":"system","subtype":"task_started","task_id":"f2","tool_use_id":"toolu_g",
        "description":"Watch the tests","is_backgrounded":false}),
    );
    let moved = feed(
        json!({"type":"system","subtype":"task_updated","task_id":"f2","patch":{"is_backgrounded":true}}),
    );
    let row = one_activity(&moved);
    let shown = (row.label.as_str(), row.state);
    assert_eq!(shown, ("Watch the tests", SessionActivityState::Running));

    let subagent = feed(
        json!({"type":"system","subtype":"task_started","task_id":"t1","tool_use_id":"toolu_bg",
        "description":"Find the model source","subagent_type":"general-purpose","is_backgrounded":true}),
    );
    let settled = feed(
        json!({"type":"system","subtype":"task_notification","task_id":"t1","tool_use_id":"toolu_bg",
        "status":"completed","output_file":"","summary":"Found it"}),
    );
    let kinds: Vec<_> = subagent
        .iter()
        .chain(&settled)
        .filter_map(|event| match event {
            SessionScopedEvent::Activity(row) => Some((row.kind.as_str(), row.state)),
            _ => None,
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("subagent", SessionActivityState::Running),
            ("subagent", SessionActivityState::Completed)
        ]
    );
}

#[test]
fn local_command_output_and_new_commands_reach_the_chat() {
    let mut bridge = prompted();
    let output = bridge.recv(
        json!({"type":"system","subtype":"local_command_output","content":"Total cost: $0.12"}),
    );
    assert!(matches!(
        &output.events[..],
        [BridgeEvent::Text { text, .. }] if text == "Total cost: $0.12"
    ));
    let commands = bridge.recv(json!({"type":"system","subtype":"commands_changed","commands":[{"name":"deploy","description":"Ship it","argumentHint":""}]}));
    let [BridgeEvent::CommandsUpdated(listed)] = &commands.events[..] else {
        panic!("expected CommandsUpdated: {:?}", commands.events);
    };
    assert_eq!(listed[0].name, "deploy");
}

#[test]
fn a_command_whose_running_row_is_removed_is_not_listed() {
    let mut bridge = initialized();
    let commands = bridge.recv(json!({"type":"system","subtype":"commands_changed","commands":[
        {"name":"agents","description":"(removed) Ask Claude to create/manage subagents","argumentHint":"","builtin":true},
        {"name":"agents","description":"Project agents skill","argumentHint":""},
        {"name":"mcp","description":"Manage MCP servers","argumentHint":"","builtin":true},
        {"name":"notes","description":"Old notes","argumentHint":""},
        {"name":"notes","description":"(removed) shadowed row","argumentHint":""},
    ]}));
    let [BridgeEvent::CommandsUpdated(listed)] = &commands.events[..] else {
        panic!("expected CommandsUpdated");
    };
    let descriptions: Vec<_> = listed.iter().map(|c| c.description.as_str()).collect();
    let expected = ["Manage MCP servers", "Old notes", "(removed) shadowed row"];
    assert_eq!(descriptions, expected);
}

#[test]
fn commands_sharing_a_name_list_the_row_that_runs() {
    let mut bridge = initialized();
    let commands = bridge.recv(json!({"type":"system","subtype":"commands_changed","commands":[
        {"name":"review","description":"Project review","argumentHint":""},
        {"name":"review","description":"Review a PR","argumentHint":"<pr>","builtin":true},
        {"name":"deploy","description":"Ship it","argumentHint":"","aliases":["ship"]},
        {"name":"deploy","description":"Other deploy","argumentHint":""},
        {"name":"cost","description":"Cost","argumentHint":"","builtin":true,"aliases":["usage"]},
        {"name":"cost","description":"Later cost","argumentHint":"","builtin":true},
    ]}));
    let BridgeEvent::CommandsUpdated(parsed) = &commands.events[0] else {
        panic!("expected CommandsUpdated");
    };
    let mut listed = sage_acp_core::CommandList::default();
    listed.replace(Ok(parsed.clone())).unwrap();
    assert_eq!(listed.omitted, 0);
    let rows: Vec<_> = listed
        .commands
        .iter()
        .map(|command| {
            (
                command.name.as_str(),
                command.description.as_str(),
                command.input_hint.as_deref(),
                command.aliases.clone(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("review", "Review a PR", Some("<pr>"), vec![]),
            ("cost", "Cost", None, vec!["usage".to_owned()]),
            ("deploy", "Ship it", None, vec!["ship".to_owned()]),
        ]
    );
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
fn mcp_servers_are_listed_and_reconnected_one_control_at_a_time() {
    use sage_acp_core::McpConnection;
    let mut bridge = initialized();
    let list = bridge
        .session_control(&SessionControl::ReadMcpServers)
        .unwrap();
    assert_eq!(list["request"], json!({"subtype": "mcp_status"}));
    assert!(bridge.controlling());
    let name = RequiredText::<128>::new("serverName", "linear").unwrap();
    let reconnect = SessionControl::ReconnectMcpServer { name };
    assert_eq!(
        bridge.session_control(&reconnect),
        Err(BridgeError::Capacity)
    );
    let listed = bridge.recv(success(
        &list,
        json!({"mcpServers": [{"name": "linear", "status": "failed", "error": "timed out",
            "config": {"type": "http", "url": "https://mcp.linear.app/mcp", "headers": {"x": "y"}}}]}),
    ));
    assert!(listed.events.is_empty());
    let Some(NativeRpcReply::McpServers(inventory)) = listed.native else {
        panic!("a server list")
    };
    assert_eq!(inventory.servers[0].connection, McpConnection::Failed);
    assert!(!bridge.controlling());
    let again = bridge.session_control(&reconnect).unwrap();
    let expected = json!({"subtype": "mcp_reconnect", "serverName": "linear"});
    assert_eq!(again["request"], expected);
    let refused = bridge.recv(refused(&again, "Server not found: linear"));
    assert!(control_refused(&refused.native, "Server not found: linear"));
    let again = bridge.session_control(&reconnect).unwrap();
    let done = bridge.recv(success(&again, json!({})));
    assert_eq!(done.native, Some(NativeRpcReply::Controlled(None)));
    let list = bridge
        .session_control(&SessionControl::ReadMcpServers)
        .unwrap();
    let odd = bridge.recv(success(&list, json!({"servers": []})));
    assert_eq!(odd.native, Some(NativeRpcReply::Rejected));
    let sign_in = SessionControl::SignInMcpServer {
        name: RequiredText::new("serverName", "linear").unwrap(),
    };
    for control in [SessionControl::ReloadMcpServers, sign_in] {
        assert_eq!(
            bridge.session_control(&control),
            Err(BridgeError::Unsupported)
        );
    }
}

#[test]
fn an_abandoned_mcp_list_frees_the_session_and_its_late_reply_is_dropped() {
    let mut bridge = initialized();
    let mut abandoned = Vec::new();
    for _ in 0..4 {
        let list = bridge
            .session_control(&SessionControl::ReadMcpServers)
            .unwrap();
        bridge.abandon_passive_requests();
        assert!(!bridge.controlling(), "an abandoned list holds nothing");
        abandoned.push(list);
    }
    let read = bridge.session_control(&SessionControl::ReadMcpServers);
    assert_eq!(read, Err(BridgeError::Capacity));
    let late = bridge.recv(success(&abandoned[0], json!({"mcpServers": []})));
    assert_eq!(late, Inbound::default());
    let late = bridge.recv(refused(&abandoned[1], "too large"));
    assert_eq!(late, Inbound::default());
    let read = bridge.session_control(&SessionControl::ReadMcpServers);
    assert!(read.is_ok());
}

#[test]
fn an_abandoned_reconnect_frees_the_session_and_counts_toward_the_bound() {
    let mut bridge = initialized();
    let reconnect = SessionControl::ReconnectMcpServer {
        name: RequiredText::new("serverName", "linear").unwrap(),
    };
    let mut abandoned = Vec::new();
    for _ in 0..4 {
        abandoned.push(bridge.session_control(&reconnect).unwrap());
        bridge.abandon_passive_requests();
        let holding = bridge.controlling();
        assert!(!holding, "an abandoned reconnect holds nothing");
    }
    assert_eq!(
        bridge.session_control(&reconnect),
        Err(BridgeError::Capacity)
    );
    let read = bridge.session_control(&SessionControl::ReadMcpServers);
    assert_eq!(read, Err(BridgeError::Capacity));
    let late = bridge.recv(success(&abandoned[0], json!({})));
    assert_eq!(late, Inbound::default());
    assert!(bridge.session_control(&reconnect).is_ok());
}

#[test]
fn an_at_mention_reaches_claude_code_as_context_or_a_path_mention() {
    for embed in [true, false] {
        let mut p = Prompt::new("prompt", "see @a.rs").unwrap();
        p.mentions = mentioned("a.rs", embed.then_some("fn a() {}\n")).1;
        let text = prompt_text(&p);
        if embed {
            assert!(text.contains("<context ref="), "{text}");
            assert!(text.contains("fn a() {}"), "{text}");
        } else {
            assert!(text.starts_with('@') && text.ends_with("a.rs"), "{text}");
        }
    }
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

fn prompt_taken_up(bridge: &mut SdkBridge, id: u64) {
    let uuid = uuid::Uuid::new_v4().to_string();
    let msg_id = format!("turn-{uuid}");
    let hi = Prompt::new("prompt", "hi").unwrap();
    send_prompt(bridge, id, &hi, None, Some(&msg_id));
    bridge.recv(lifecycle(&uuid, "queued"));
    bridge.recv(lifecycle(&uuid, "started"));
}

fn taken_up() -> SdkBridge {
    let mut bridge = initialized();
    prompt_taken_up(&mut bridge, 3);
    bridge
}

#[test]
fn a_message_sent_mid_turn_is_queued_and_the_turn_ends_after_it_runs() {
    let mut bridge = prompted();
    let (user, uuid) = bridge.steer("also check the tests").unwrap();
    assert_eq!(user["type"], "user");
    assert_eq!(user["uuid"], uuid.as_str());
    let content = json!([{"type":"text","text":"also check the tests"}]);
    assert_eq!(user["message"]["content"], content);
    let queued = bridge.recv(lifecycle(&uuid, "queued"));
    assert_eq!(queued.steers, [(uuid.clone(), true)]);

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
fn a_message_taken_up_at_a_tool_boundary_ends_with_the_one_result() {
    let mut bridge = prompted();
    let (_, uuid) = bridge.steer("stop after this").unwrap();
    bridge.recv(lifecycle(&uuid, "queued"));
    let started = bridge.recv(lifecycle(&uuid, "started"));
    assert_eq!(started.steers, [(uuid.clone(), true)]);
    bridge.recv(lifecycle(&uuid, "completed"));
    assert!(ended(&bridge.recv(finished())));
}

#[test]
fn a_build_that_reports_no_lifecycle_ends_the_turn_on_its_result() {
    let mut bridge = prompted();
    bridge.steer("later").unwrap();
    let result = bridge.recv(finished());
    assert!(ended(&result), "nothing would ever say the message ran");
}

#[test]
fn a_held_turn_ends_when_its_waiting_message_is_dropped() {
    let mut bridge = taken_up();
    let (_, uuid) = bridge.steer("later").unwrap();
    assert!(!ended(&bridge.recv(finished())));
    let dropped = bridge.recv(lifecycle(&uuid, "cancelled"));
    assert_eq!(dropped.steers, [(uuid, false)]);
    assert!(ended(&dropped));
}

#[test]
fn stopping_withdraws_waiting_messages_before_interrupting() {
    let mut bridge = prompted();
    let (_, first) = bridge.steer("one").unwrap();
    let (_, second) = bridge.steer("two").unwrap();
    let cancel = bridge.outbound(BridgeCommand::Cancel).unwrap();
    let withdraw = |uuid: &str| json!({"subtype":"cancel_async_message","message_uuid":uuid});
    assert_eq!(cancel["request"], withdraw(&first));
    assert!(
        bridge.steer("three").is_err(),
        "nothing joins a stopping turn"
    );
    let next = bridge.recv(success(&cancel, json!({"cancelled":true})));
    assert_eq!(next.steers, [(first, false)]);
    assert_eq!(next.replies[0]["request"], withdraw(&second));
    let next = bridge.recv(refused(&next.replies[0], "not queued"));
    assert_eq!(next.steers, [(second, false)]);
    let interrupt = &next.replies[0];
    assert_eq!(interrupt["request"]["subtype"], "interrupt");
    bridge.recv(success(interrupt, json!({"still_queued":[]})));
    let result = bridge.recv(interrupted());
    assert_eq!(turn_end(&result, 3), Some(&TurnOutcome::Cancelled));
}

#[test]
fn a_message_needs_a_running_turn_and_an_unsent_one_is_forgotten() {
    let mut bridge = initialized();
    assert!(bridge.steer("idle").is_err());
    prompt(&mut bridge, 3);
    let (_, uuid) = bridge.steer("never written").unwrap();
    bridge.undo(&Sent::Steer(uuid));
    assert!(ended(&bridge.recv(finished())));
}

#[test]
fn stopping_while_a_run_end_is_held_ends_the_turn_once_the_message_is_withdrawn() {
    let mut bridge = taken_up();
    let (_, uuid) = bridge.steer("later").unwrap();
    assert!(!ended(&bridge.recv(finished())));
    let cancel = bridge.outbound(BridgeCommand::Cancel).unwrap();
    let withdrawn = bridge.recv(success(&cancel, json!({"cancelled":true})));
    assert_eq!(withdrawn.steers, [(uuid, false)]);
    let idle = withdrawn.replies.is_empty();
    assert!(idle, "Claude Code is idle; nothing to interrupt");
    assert_eq!(turn_end(&withdrawn, 3), Some(&TurnOutcome::Cancelled));
}

#[test]
fn a_late_withdrawal_reply_never_interrupts_the_next_turn() {
    let mut bridge = taken_up();
    bridge.steer("later").unwrap();
    let cancel = bridge.outbound(BridgeCommand::Cancel).unwrap();
    assert!(!ended(&bridge.recv(finished())));
    let answered = bridge.recv(success(&cancel, json!({"cancelled":true})));
    assert!(answered.replies.is_empty());
    assert_eq!(turn_end(&answered, 3), Some(&TurnOutcome::Cancelled));
    prompt(&mut bridge, 4);
    let next = bridge.recv(finished());
    assert_eq!(turn_end(&next, 4), Some(&TurnOutcome::Completed));
}

#[test]
fn a_message_taken_up_while_its_withdrawal_is_in_flight_is_interrupted_in_its_turn() {
    let mut bridge = taken_up();
    let (_, uuid) = bridge.steer("later").unwrap();
    let cancel = bridge.outbound(BridgeCommand::Cancel).unwrap();
    assert!(!ended(&bridge.recv(finished())));
    let started = bridge.recv(lifecycle(&uuid, "started"));
    assert_eq!(started.replies[0]["request"]["subtype"], "interrupt");
    let reply = bridge.recv(success(&cancel, json!({"cancelled":false})));
    assert!(reply.replies.is_empty(), "one interrupt is enough");
    let end = bridge.recv(interrupted());
    assert_eq!(turn_end(&end, 3), Some(&TurnOutcome::Cancelled));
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

fn text_item(chunk: &Inbound) -> String {
    match &chunk.events[0] {
        BridgeEvent::Text {
            item_id: Some(id), ..
        } => id.clone(),
        other => panic!("expected Text with id: {other:?}"),
    }
}

#[test]
fn answer_text_on_either_side_of_a_tool_call_stays_two_items() {
    let mut bridge = prompted();
    let text = |bridge: &mut SdkBridge, message: &str, text: &str| {
        bridge.recv(json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":message}}}));
        text_item(&bridge.recv(text_delta(0, text)))
    };
    let before = text(&mut bridge, "msg_a", "File exists.");
    let after = text(&mut bridge, "msg_b", "I added a line.");
    assert_eq!(before, "msg_a:0");
    assert_eq!(after, "msg_b:0");

    let mut delta = |index: u64, text: &str| text_item(&bridge.recv(text_delta(index, text)));
    assert_eq!(delta(0, " More."), "msg_b:0");
    assert_eq!(delta(2, "Second block."), "msg_b:2");
    assert_eq!(delta(2, " Continued."), "msg_b:2");

    let unstreamed = bridge.recv(
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"msg_c","content":[
            {"type":"text","text":"Signed out."},
        ]}}),
    );
    assert_eq!(
        unstreamed.events,
        [BridgeEvent::Text {
            item_id: Some("msg_c:0".into()),
            text: "Signed out.".into(),
            complete: true,
        }]
    );
}

#[test]
fn startup_diagnostics_low_limits_and_provider_errors_follow_zero_spam_rules() {
    use sage_acp_protocol::intent::session_event::SessionNoticeLevel;
    let mut bridge = initialized();
    let init = bridge.recv(
        json!({"type": "system", "subtype": "init", "session_id": SESSION,
        "mcp_servers": [{"name": "linear", "status": "needs-auth"}],
        "plugin_errors": [{"plugin": "lint", "message": "manifest missing"}]}),
    );
    assert_eq!(init.session.len(), 2);
    for event in &init.session {
        let SessionScopedEvent::Notice(notice) = event else {
            panic!("expected diagnostic notice");
        };
        assert!(
            notice.diagnostic,
            "MCP/plugin startup noise must be diagnostic"
        );
    }

    let limit = bridge.recv(json!({"type": "rate_limit_event", "rate_limit_info": {
        "status": "allowed_warning", "rateLimitType": "five_hour",
        "utilization": 0.55, "resetsAt": 1_795_600_000}}));
    let [SessionScopedEvent::Notice(notice)] = &limit.session[..] else {
        panic!("expected limit notice");
    };
    assert_eq!(notice.level, SessionNoticeLevel::Info);
    assert!(matches!(
        &limit.events[..],
        [BridgeEvent::RateLimitWindow { limit_reached: false, window }]
            if window.used_percent == 55 && window.window_minutes == Some(300)
    ));

    prompt(&mut bridge, 3);
    let err = bridge.recv(json!({"type": "result", "subtype": "error_during_execution", "is_error": true,
        "result": r#"API Error: 401 {"type":"error","error":{"type":"authentication_error","message":"Invalid API key"}}"#,
        "total_cost_usd": 0.015,
        "modelUsage": {"claude-sonnet-4-5": {"inputTokens": 120, "outputTokens": 45,
            "cacheReadInputTokens": 300, "cacheCreationInputTokens": 10,
            "costUSD": 0.015, "contextWindow": 200000}}}));
    assert!(matches!(
        turn_end(&err, 3),
        Some(TurnOutcome::AuthRequired { detail }) if !detail.contains('{') && detail.contains("Invalid API key")
    ));
    assert!(err.events.iter().any(|ev| matches!(
        ev,
        BridgeEvent::TurnSpend(spend)
            if spend.model_id.as_deref() == Some("claude-sonnet-4-5")
                && spend.input_tokens == 120
                && spend.output_tokens == 45
                && spend.cost_micros == Some(15_000)
    )));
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
fn server_tool_use_and_ambient_housekeeping_tasks_are_handled_accurately() {
    let mut bridge = prompted();
    let server_tools = bridge.recv(json!({"type": "assistant", "message": {"id": "msg_srv_1", "content": [
        { "type": "server_tool_use", "id": "srvu_1", "name": "web_search", "input": { "query": "rust serde" } },
        { "type": "web_search_tool_result", "tool_use_id": "srvu_1", "content": [{ "type": "text", "text": "Found docs" }] }
    ]}}));
    assert!(server_tools.events.iter().any(|ev| matches!(
        ev,
        BridgeEvent::ToolStart { id, name, .. } if id == "srvu_1" && name == "web_search"
    )));
    assert!(server_tools.events.iter().any(|ev| matches!(
        ev,
        BridgeEvent::ToolFinish { id, failed: false, text: Some(t), .. } if id == "srvu_1" && t == "Found docs"
    )));
    let task = |id: &str, description: &str, flag: &str| {
        let mut frame = json!({"type": "system", "subtype": "task_started",
            "task_id": id, "description": description});
        frame[flag] = json!(true);
        frame
    };
    let ambient = bridge.recv(task("amb_1", "Internal index refresh", "ambient"));
    assert!(ambient.session.is_empty());
    let skipped = bridge.recv(task("skip_1", "Hidden task", "skip_transcript"));
    assert!(skipped.session.is_empty());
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
