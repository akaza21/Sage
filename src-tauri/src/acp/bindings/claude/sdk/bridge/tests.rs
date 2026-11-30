use std::sync::Arc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::*;
use crate::acp::{
    prompt_mentions::{MentionRoot, resolve},
    service::prompt_files::{Resource, Resources},
    transcript_quote::Prompt,
};
use sage_acp_protocol::{
    contract::SafeText,
    intent::{
        CapabilitySnapshotV1, NormalizedPlanState, PermissionOptionKind, ToolCategory,
        session_event::SessionScopedEvent,
    },
    permissions::PermissionDecision,
};

pub(super) const SESSION: &str = "0b7d6c8e-3c1a-4f7e-9a51-2f6d8c1e4b90";

fn caps() -> CapabilitySnapshotV1 {
    crate::acp::bindings::claude::sdk::runtime::sdk_capabilities(
        "2.1.332",
        true,
        Default::default(),
    )
}

pub(super) fn initialized() -> SdkBridge {
    let mut bridge = SdkBridge::new(SESSION.into(), None);
    let sdk = bridge.outbound(BridgeCommand::Initialize).unwrap();
    assert_eq!(sdk["request"]["subtype"], "initialize");
    let reply = json!({
        "commands": [{"name":"compact","description":"Compact the chat","argumentHint":"[focus]"}],
        "current_permission_mode": "default",
        "models": [{"value":"sonnet","displayName":"Sonnet","supportsEffort":true,"supportedEffortLevels":["low","high"]}],
    });
    let init = bridge.inbound(&success(&sdk, reply)).unwrap();
    let [BridgeEvent::Initialized { settings, commands }] = &init.events[..] else {
        panic!("expected Initialized: {:?}", init.events);
    };
    assert_eq!(settings.mode, "default");
    assert_eq!(commands[0].name, "compact");

    let sdk = bridge.outbound(BridgeCommand::StartSession).unwrap();
    assert_eq!(sdk["request"]["subtype"], "get_settings");
    let ready = bridge
        .inbound(&success(&sdk, json!({"applied":{}})))
        .unwrap();
    let [BridgeEvent::SessionReady { commands }] = &ready.events[..] else {
        panic!("expected SessionReady: {:?}", ready.events);
    };
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].name, "compact");
    assert_eq!(commands[0].description, "Compact the chat");
    assert_eq!(commands[0].input_hint.as_deref(), Some("[focus]"));
    bridge
}

pub(super) fn success(request: &Value, response: Value) -> Value {
    json!({"type":"control_response","response":{"subtype":"success","request_id":request["request_id"],"response":response}})
}

pub(super) fn prompt(bridge: &mut SdkBridge, id: u64) -> Value {
    let p = Prompt::new("prompt", "hi").unwrap();
    bridge
        .outbound(BridgeCommand::Prompt {
            client_request_id: id.to_string(),
            prompt: &p,
            capabilities: None,
            message_id: None,
        })
        .unwrap()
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

#[test]
fn a_turn_streams_text_runs_an_approved_tool_and_completes_with_usage() {
    let mut bridge = initialized();
    let user = prompt(&mut bridge, 3);
    assert_eq!(
        user["message"]["content"],
        json!([{"type":"text","text":"hi"}])
    );
    assert_eq!(user["session_id"], SESSION);

    bridge
        .inbound(&json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":"msg_1"}}}))
        .unwrap();
    let chunk = bridge
        .inbound(&json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Writing"}}}))
        .unwrap();
    assert_eq!(
        chunk.events,
        [BridgeEvent::Text {
            item_id: Some("msg_1:0".into()),
            text: "Writing".into(),
            complete: false,
        }]
    );

    let assistant = bridge.inbound(&json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"msg_1","content":[
        {"type":"text","text":"Writing"},
        {"type":"tool_use","id":"toolu_1","name":"Write","input":{"file_path":"/w/a.txt","content":"x\n"}}
    ],"usage":{"input_tokens":2,"output_tokens":4,"cache_read_input_tokens":100,"cache_creation_input_tokens":0}}})).unwrap();
    assert_eq!(assistant.events.len(), 1, "streamed text is not repeated");
    let BridgeEvent::ToolStart { id, name, input } = &assistant.events[0] else {
        panic!("expected ToolStart: {:?}", assistant.events);
    };
    let spec = crate::acp::bindings::claude::sdk::tools::ToolSpec::from_call(name, input);
    assert_eq!(
        (id.as_str(), spec.category),
        ("toolu_1", ToolCategory::Edit)
    );

    let ask_inbound = bridge
        .inbound(&json!({"type":"control_request","request_id":"cli-7","request":{
            "subtype":"can_use_tool","tool_name":"Write","tool_use_id":"toolu_1",
            "input":{"file_path":"/w/a.txt","content":"x\n"},
            "permission_suggestions":[{"type":"setMode","mode":"acceptEdits","destination":"session"}]
        }}))
        .unwrap();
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

    let decision = PermissionDecision::AllowAlways(Some(
        SafeText::new("scope", "allow-always-accept-edits").unwrap(),
    ));
    let reply = bridge
        .outbound(BridgeCommand::ResolvePermission {
            wire_id: &ask.wire_id,
            decision: &decision,
        })
        .unwrap();
    assert_eq!(reply["response"]["request_id"], "cli-7");
    assert_eq!(reply["response"]["response"]["behavior"], "allow");
    assert_eq!(
        reply["response"]["response"]["updatedInput"]["file_path"],
        "/w/a.txt"
    );
    assert_eq!(
        reply["response"]["response"]["updatedPermissions"][0]["mode"],
        "acceptEdits"
    );

    let done = bridge
        .inbound(
            &json!({"type":"user","parent_tool_use_id":null,"message":{"role":"user","content":[
                {"type":"tool_result","tool_use_id":"toolu_1","content":"File created"}
            ]}}),
        )
        .unwrap();
    assert!(matches!(
        &done.events[..],
        [BridgeEvent::ToolFinish { id, failed: false, .. }] if id == "toolu_1"
    ));

    let result = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
        "usage":{"input_tokens":2,"output_tokens":4,"cache_read_input_tokens":100,"cache_creation_input_tokens":0},
        "modelUsage":{"claude-sonnet-5-5":{"contextWindow":200000}}}))
        .unwrap();
    assert_eq!(usage_events(&result), [(106, Some(200_000))]);
    assert_eq!(turn_end(&result, 3), Some(&TurnOutcome::Completed));
}

#[test]
fn the_context_reported_is_the_last_main_thread_call_not_the_turns_summed_spend() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    for (input, cached, output) in [(10, 40_000, 300), (5, 41_000, 120)] {
        bridge
            .inbound(&json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m","content":[],
                "usage":{"input_tokens":input,"output_tokens":output,"cache_read_input_tokens":cached,"cache_creation_input_tokens":0}}}))
            .unwrap();
    }
    bridge
        .inbound(&json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"synthetic","content":[],
            "usage":{"input_tokens":0,"output_tokens":0}}}))
        .unwrap();
    let result = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
        "usage":{"input_tokens":15,"output_tokens":420,"cache_read_input_tokens":81_000,"cache_creation_input_tokens":0},
        "modelUsage":{"claude-opus-5-5":{"contextWindow":1_000_000}}}))
        .unwrap();
    assert_eq!(usage_events(&result), [(41_125, Some(1_000_000))]);

    prompt(&mut bridge, 4);
    bridge
        .inbound(&json!({"type":"system","subtype":"compact_boundary",
            "compact_metadata":{"trigger":"manual","pre_tokens":41_125,"post_tokens":3_200}}))
        .unwrap();
    let compacted = bridge
        .inbound(
            &json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
        "usage":{"input_tokens":0,"output_tokens":0},
        "modelUsage":{"claude-opus-5-5":{"contextWindow":1_000_000}}}),
        )
        .unwrap();
    assert_eq!(usage_events(&compacted), [(3_200, Some(1_000_000))]);
}

#[test]
fn no_context_is_reported_before_any_model_call_states_one() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let result = bridge
        .inbound(
            &json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
        "usage":{"input_tokens":0,"output_tokens":0},
        "modelUsage":{"claude-opus-5-5":{"contextWindow":1_000_000}}}),
        )
        .unwrap();
    assert!(usage_events(&result).is_empty());
}

#[test]
fn a_compaction_without_its_compacted_size_clears_the_context_until_a_model_call_states_it() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    bridge
        .inbound(&json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m","content":[],
            "usage":{"input_tokens":5,"output_tokens":120,"cache_read_input_tokens":190_000,"cache_creation_input_tokens":0}}}))
        .unwrap();
    bridge
        .inbound(
            &json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
            "usage":{},"modelUsage":{"claude-opus-5-5":{"contextWindow":1_000_000}}}),
        )
        .unwrap();

    prompt(&mut bridge, 4);
    let compacted = bridge
        .inbound(&json!({"type":"system","subtype":"compact_boundary",
            "compact_metadata":{"trigger":"auto","pre_tokens":190_125}}))
        .unwrap();
    assert_eq!(usage_events(&compacted), [(0, Some(1_000_000))]);
    let failed = bridge
        .inbound(
            &json!({"type":"result","subtype":"error_during_execution","is_error":true,
            "usage":{},"modelUsage":{"claude-opus-5-5":{"contextWindow":1_000_000}}}),
        )
        .unwrap();
    assert!(usage_events(&failed).is_empty());
    assert!(matches!(
        turn_end(&failed, 4),
        Some(TurnOutcome::Failed { .. })
    ));

    prompt(&mut bridge, 5);
    let compacted = bridge
        .inbound(&json!({"type":"system","subtype":"compact_boundary",
            "compact_metadata":{"trigger":"manual","pre_tokens":3_000}}))
        .unwrap();
    assert_eq!(usage_events(&compacted), [(0, Some(1_000_000))]);
    let interrupt = bridge.outbound(BridgeCommand::Cancel).unwrap();
    bridge.inbound(&success(&interrupt, json!({}))).unwrap();
    let cancelled = bridge
        .inbound(
            &json!({"type":"result","subtype":"error_during_execution","is_error":true,"usage":{}}),
        )
        .unwrap();
    assert!(usage_events(&cancelled).is_empty());
    assert_eq!(turn_end(&cancelled, 5), Some(&TurnOutcome::Cancelled));

    prompt(&mut bridge, 6);
    bridge
        .inbound(&json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m2","content":[],
            "usage":{"input_tokens":3_000,"output_tokens":200,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}))
        .unwrap();
    let result = bridge
        .inbound(
            &json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
            "usage":{},"modelUsage":{"claude-opus-5-5":{"contextWindow":1_000_000}}}),
        )
        .unwrap();
    assert_eq!(usage_events(&result), [(3_200, Some(1_000_000))]);
}

#[test]
fn token_counts_too_large_to_add_up_are_reported_as_unknown() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let call = |usage: Value| json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m","content":[],"usage":usage}});
    let counted = bridge
        .inbound(&call(
            json!({"input_tokens":5,"output_tokens":120,"cache_read_input_tokens":41_000}),
        ))
        .unwrap();
    assert!(usage_events(&counted).is_empty());
    let overflowed = bridge
        .inbound(&call(
            json!({"input_tokens":u64::MAX,"output_tokens":0,"cache_read_input_tokens":1}),
        ))
        .unwrap();
    assert_eq!(usage_events(&overflowed), [(0, None)]);
    let result = bridge
        .inbound(
            &json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
            "usage":{"input_tokens":u64::MAX,"output_tokens":1},
            "modelUsage":{"claude-opus-5-5":{"contextWindow":1_000_000}}}),
        )
        .unwrap();
    assert!(usage_events(&result).is_empty());
    assert_eq!(turn_end(&result, 3), Some(&TurnOutcome::Completed));
}

#[test]
fn a_rejected_tool_is_denied_and_its_failure_text_is_shown() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    bridge
        .inbound(
            &json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m","content":[
        {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"rm -rf build"}}]}}),
        )
        .unwrap();
    let ask_inbound = bridge
        .inbound(&json!({"type":"control_request","request_id":"r1","request":{
            "subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"t1","input":{"command":"rm -rf build"}}}))
        .unwrap();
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
    let failed = bridge
        .inbound(&json!({"type":"user","parent_tool_use_id":null,"message":{"content":[
        {"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"Permission denied"}]}]}}))
        .unwrap();
    assert!(matches!(
        &failed.events[..],
        [BridgeEvent::ToolFinish { id, failed: true, text: Some(msg), .. }]
            if id == "t1" && msg == "Permission denied"
    ));
}

#[test]
fn an_interrupted_turn_ends_cancelled_even_when_claude_reports_an_error() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let interrupt = bridge.outbound(BridgeCommand::Cancel).unwrap();
    assert_eq!(interrupt["request"]["subtype"], "interrupt");
    assert!(
        bridge
            .inbound(&success(&interrupt, json!({})))
            .unwrap()
            .events
            .is_empty()
    );
    let result = bridge
        .inbound(
            &json!({"type":"result","subtype":"error_during_execution","is_error":true,"usage":{}}),
        )
        .unwrap();
    assert_eq!(turn_end(&result, 3), Some(&TurnOutcome::Cancelled));
}

#[test]
fn a_sign_in_failure_ends_the_turn_with_the_auth_required_error() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let assistant = bridge
        .inbound(&json!({"type":"assistant","parent_tool_use_id":null,"error":"authentication_failed",
        "message":{"id":"synthetic","content":[{"type":"text","text":"Not logged in · Please run /login"}]}}))
        .unwrap();
    assert!(matches!(
        &assistant.events[..],
        [BridgeEvent::Text { text, .. }] if text == "Not logged in · Please run /login"
    ));
    let result = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":true,"result":"Not logged in","usage":{}}))
        .unwrap();
    assert_eq!(
        turn_end(&result, 3),
        Some(&TurnOutcome::AuthRequired {
            detail: "Not logged in".into()
        })
    );
}

#[test]
fn todo_write_replaces_the_plan_instead_of_adding_a_tool_row() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let plan = bridge
        .inbound(&json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m","content":[
        {"type":"tool_use","id":"t","name":"TodoWrite","input":{"todos":[{"content":"Ship","activeForm":"Shipping","status":"in_progress"}]}}]}}))
        .unwrap();
    let [BridgeEvent::Plan(entries)] = &plan.events[..] else {
        panic!("expected Plan: {:?}", plan.events);
    };
    assert_eq!(entries[0].label.as_str(), "Shipping");
    assert_eq!(entries[0].state, NormalizedPlanState::InProgress);
    let result = bridge
        .inbound(&json!({"type":"user","parent_tool_use_id":null,"message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"ok"}]}}))
        .unwrap();
    assert!(result.events.is_empty());
}

#[test]
fn effort_changes_apply_as_a_flag_setting_and_echo_the_config() {
    let mut bridge = initialized();
    let sdk = bridge
        .outbound(BridgeCommand::SetConfig {
            config_id: "effort",
            value: "high",
        })
        .unwrap();
    assert_eq!(
        sdk["request"],
        json!({"subtype":"apply_flag_settings","settings":{"effortLevel":"high"}})
    );
    let updated = bridge.inbound(&success(&sdk, json!({}))).unwrap();
    let [BridgeEvent::ConfigUpdated(settings)] = &updated.events[..] else {
        panic!("expected ConfigUpdated: {:?}", updated.events);
    };
    assert_eq!(settings.effort, "high");
    assert_eq!(
        bridge.outbound(BridgeCommand::SetConfig {
            config_id: "effort",
            value: "turbo",
        }),
        Err(BridgeError::Unsupported)
    );
}

#[test]
fn subagent_traffic_and_unserved_control_requests_stay_out_of_the_parent_transcript() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let nested = bridge
        .inbound(&json!({"type":"stream_event","parent_tool_use_id":"toolu_task","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"inner"}}}))
        .unwrap();
    assert_eq!(nested, Inbound::default());
    let hook = bridge
        .inbound(&json!({"type":"control_request","request_id":"h1","request":{"subtype":"hook_callback","callback_id":"x"}}))
        .unwrap();
    assert!(hook.events.is_empty());
    assert_eq!(hook.replies[0]["response"]["subtype"], "error");
    assert_eq!(hook.replies[0]["response"]["request_id"], "h1");
}

#[test]
fn attachments_become_text_image_and_document_content() {
    let mut bridge = initialized();
    let caps = caps();
    let mut p = Prompt::new("prompt", "see").unwrap();
    p.resources = Resources(Arc::new(vec![
        Resource {
            id: "a".into(),
            name: "notes.md".into(),
            bytes: b"# Notes".to_vec(),
        },
        Resource {
            id: "a".into(),
            name: "shot.png".into(),
            bytes: STANDARD.decode("iVBORw0KGgoAAAANSUhEUg==").unwrap(),
        },
        Resource {
            id: "a".into(),
            name: "spec.pdf".into(),
            bytes: STANDARD.decode("JVBERi0xLjcKJeLjz9MK").unwrap(),
        },
        Resource {
            id: "a".into(),
            name: "bundle.zip".into(),
            bytes: STANDARD.decode("UEsDBBQAAAAIAGFiY2RlZg==").unwrap(),
        },
    ]));
    let user = bridge
        .outbound(BridgeCommand::Prompt {
            client_request_id: "3".into(),
            prompt: &p,
            capabilities: Some(&caps),
            message_id: None,
        })
        .unwrap();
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

#[test]
fn a_linked_file_becomes_a_mention_claude_code_reads() {
    let dir = std::env::temp_dir().join(format!("sage-link-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let space = dir.join("my notes.md");
    std::fs::write(&space, "hello\n").unwrap();
    let workspace = sage_workspace::Workspace::open("project", "r1", &dir).unwrap();
    let root = [MentionRoot {
        workspace,
        name: "project".into(),
    }];
    let caps = caps();
    let mut p = Prompt::new("prompt", "see @\"my notes.md\"").unwrap();
    p.mentions = resolve(&["my notes.md".to_owned()], &root, false, 100_000);
    let mut bridge = initialized();
    let user = bridge
        .outbound(BridgeCommand::Prompt {
            client_request_id: "3".into(),
            prompt: &p,
            capabilities: Some(&caps),
            message_id: None,
        })
        .unwrap();
    let canonical = dunce_or_plain(&space);
    let expected = format!("@\"{canonical}\"");
    assert_eq!(user["message"]["content"][1]["text"], expected);
    let _ = std::fs::remove_dir_all(dir);
}

fn dunce_or_plain(path: &std::path::Path) -> String {
    let s = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let text = s.display().to_string();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

#[test]
fn bypass_permissions_mode_is_offered_for_runtime_switch_in_sdk() {
    let mut bridge = initialized();
    let frame = bridge
        .outbound(BridgeCommand::SetMode("bypassPermissions"))
        .expect("bypassPermissions accepted on runtime SetMode");
    assert_eq!(frame["request"]["subtype"], "set_permission_mode");
    assert_eq!(frame["request"]["mode"], "bypassPermissions");
    assert_eq!(
        bridge.outbound(BridgeCommand::SetMode("dontAsk")),
        Err(BridgeError::Unsupported)
    );
}

#[test]
fn a_mode_claude_code_switches_to_itself_reaches_the_picker_once() {
    let mut bridge = initialized();
    let status = |mode: &str| json!({"type":"system","subtype":"status","status":null,"permissionMode":mode});
    let updated = bridge.inbound(&status("acceptEdits")).unwrap();
    assert_eq!(
        updated.events,
        [BridgeEvent::ModeUpdated("acceptEdits".into())]
    );
    assert!(
        bridge
            .inbound(&status("acceptEdits"))
            .unwrap()
            .events
            .is_empty()
    );
    assert!(
        bridge
            .inbound(&status("dontAsk"))
            .unwrap()
            .events
            .is_empty()
    );
}

#[test]
fn withdrawn_and_outlived_approvals_cancel_their_cards() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let ask = |bridge: &mut SdkBridge, request: &str| {
        let asked = bridge
            .inbound(&json!({"type":"control_request","request_id":request,"request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}))
            .unwrap();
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
    let cancel = bridge
        .inbound(&json!({"type":"control_cancel_request","request_id":"r1"}))
        .unwrap();
    assert_eq!(cancel.events, [BridgeEvent::PermissionWithdrawn(withdrawn)]);
    let ended = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false}))
        .unwrap();
    assert!(
        ended
            .events
            .contains(&BridgeEvent::PermissionWithdrawn(outlived.clone()))
    );
    assert!(bridge.permissions.is_empty());
    let late = bridge.outbound(BridgeCommand::ResolvePermission {
        wire_id: &outlived,
        decision: &PermissionDecision::AllowOnce,
    });
    assert_eq!(late, Err(BridgeError::Unsupported));
    let after = bridge
        .inbound(&json!({"type":"control_request","request_id":"r3","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"ls"}}}))
        .unwrap();
    assert!(after.started, "an approval with no turn running opens one");
    assert!(after.replies.is_empty());
    assert!(matches!(
        &after.events[..],
        [BridgeEvent::ToolStart { .. }, BridgeEvent::PermissionAsk(_)]
    ));
}

#[test]
fn an_approval_before_its_tool_use_shows_one_row() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    bridge
        .inbound(&json!({"type":"control_request","request_id":"r1","request":{"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"t1","input":{"command":"ls"}}}))
        .unwrap();
    let assistant = bridge
        .inbound(&json!({"type":"assistant","message":{"id":"m","content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}))
        .unwrap();
    assert!(assistant.events.is_empty());
}

#[test]
fn an_interrupt_claude_code_never_received_does_not_cancel_the_turn() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let interrupt = bridge.outbound(BridgeCommand::Cancel).unwrap();
    bridge.undo(&SdkBridge::sent(&interrupt).unwrap());
    let ended = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false}))
        .unwrap();
    assert_eq!(turn_end(&ended, 3), Some(&TurnOutcome::Completed));
}

#[test]
fn a_reply_too_large_to_read_fails_its_request() {
    let mut bridge = SdkBridge::new(SESSION.into(), None);
    let sdk = bridge.outbound(BridgeCommand::Initialize).unwrap();
    let kept = SdkBridge::essentials(&success(&sdk, json!({"commands": []}))).unwrap();
    let inbound = bridge.inbound(&kept).unwrap();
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
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let asked = bridge
        .inbound(&json!({"type":"control_request","request_id":"q1","request":{"subtype":"can_use_tool","tool_name":"AskUserQuestion","input":{"questions":[]}}}))
        .unwrap();
    assert!(asked.events.is_empty());
    assert_eq!(asked.replies[0]["response"]["response"]["behavior"], "deny");
}

#[test]
fn a_turn_ends_tool_rows_claude_code_never_finished_as_failed() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    bridge
        .inbound(&json!({"type":"assistant","message":{"id":"m","content":[
            {"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/w/big.png"}}]}}))
        .unwrap();
    let ended = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false}))
        .unwrap();
    assert!(ended.events.iter().any(|e| matches!(
        e,
        BridgeEvent::ToolFinish { id, failed: true, .. } if id == "t1"
    )));
}

#[test]
fn a_cli_that_starts_outside_the_picker_modes_fails_initialize() {
    let mut bridge = SdkBridge::new(SESSION.into(), None);
    let sdk = bridge.outbound(BridgeCommand::Initialize).unwrap();
    let inbound = bridge
        .inbound(&success(
            &sdk,
            json!({"current_permission_mode":"bypassPermissions"}),
        ))
        .unwrap();
    assert!(matches!(
        &inbound.events[..],
        [BridgeEvent::PendingFailed { pending: FailedPending::Initialize, message }]
            if message.contains("permission mode")
    ));
}

#[test]
fn claude_codes_status_messages_become_notices_and_activities() {
    use sage_acp_protocol::intent::session_event::SessionActivityState;
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let state = |inbound: &Inbound| match &inbound.session[..] {
        [SessionScopedEvent::Activity(activity)] => {
            (activity.kind.as_str().to_owned(), activity.state)
        }
        other => panic!("one activity: {other:?}"),
    };
    let compacting = bridge
        .inbound(&json!({"type":"system","subtype":"status","status":"compacting"}))
        .unwrap();
    assert_eq!(
        state(&compacting),
        ("compaction".into(), SessionActivityState::Running)
    );
    let done = bridge
        .inbound(
            &json!({"type":"system","subtype":"status","status":null,"compact_result":"success"}),
        )
        .unwrap();
    assert_eq!(
        state(&done),
        ("compaction".into(), SessionActivityState::Completed)
    );
    let boundary = bridge.inbound(&json!({"type":"system","subtype":"compact_boundary","compact_metadata":{"trigger":"auto","pre_tokens":9000,"post_tokens":1200}})).unwrap();
    let [SessionScopedEvent::Activity(compact)] = &boundary.session[..] else {
        panic!("compaction activity expected, got {:?}", boundary.session)
    };
    assert_eq!(compact.kind.as_str(), "compaction");
    assert_eq!(compact.label.as_str(), "Context compacted");
    assert_eq!(compact.state, SessionActivityState::Completed);
    assert!(
        compact
            .progress
            .as_ref()
            .is_some_and(|p| p.as_str().contains("9000") && p.as_str().contains("1200"))
    );

    let task = bridge.inbound(&json!({"type":"system","subtype":"task_started","task_id":"b1","description":"Run the test suite"})).unwrap();
    assert_eq!(
        state(&task),
        ("backgroundTask".into(), SessionActivityState::Running)
    );
    let finished = bridge.inbound(&json!({"type":"system","subtype":"task_notification","task_id":"b1","status":"completed","output_file":"/tmp/x","summary":"All tests passed"})).unwrap();
    assert_eq!(
        state(&finished),
        ("backgroundTask".into(), SessionActivityState::Completed)
    );

    let limit = bridge.inbound(&json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed_warning","rateLimitType":"five_hour","utilization":0.91}})).unwrap();
    let [SessionScopedEvent::Notice(notice)] = &limit.session[..] else {
        panic!("notice")
    };
    assert!(notice.text.as_str().contains("5-hour limit (91% used)"));
    let quiet = bridge
        .inbound(&json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}))
        .unwrap();
    assert!(quiet.session.is_empty());

    bridge.inbound(&json!({"type":"system","subtype":"api_retry","attempt":2,"max_retries":10,"retry_delay_ms":500,"error_status":529,"error":"overloaded"})).unwrap();
    let ended = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false}))
        .unwrap();
    assert_eq!(
        state(&ended),
        ("retry".into(), SessionActivityState::Completed)
    );
}

#[test]
fn a_tasks_last_report_ends_it_and_one_for_an_unknown_task_is_ignored() {
    use sage_acp_protocol::intent::session_event::SessionActivityState;
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let unknown = bridge
        .inbound(
            &json!({"type":"system","subtype":"task_notification","task_id":"gone",
            "status":"completed","output_file":"","summary":"Done"}),
        )
        .unwrap();
    assert!(unknown.session.is_empty(), "{:?}", unknown.session);
    bridge
        .inbound(
            &json!({"type":"system","subtype":"task_started","task_id":"b1",
            "description":"Serve the docs","is_backgrounded":true}),
        )
        .unwrap();
    let ended = bridge
        .inbound(
            &json!({"type":"system","subtype":"task_notification","task_id":"b1",
            "output_file":"","summary":"Exited"}),
        )
        .unwrap();
    let [SessionScopedEvent::Activity(row)] = &ended.session[..] else {
        panic!("{:?}", ended.session)
    };
    assert_eq!(row.state, SessionActivityState::Completed);
}

#[test]
fn many_foreground_tasks_do_not_make_a_running_background_task_forgotten() {
    use sage_acp_protocol::intent::session_event::SessionActivityState;
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let mut feed = |frame: Value| bridge.inbound(&frame).unwrap().session;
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
    let [SessionScopedEvent::Activity(row)] = &ended[..] else {
        panic!("{ended:?}")
    };
    assert_eq!(row.state, SessionActivityState::Completed);
}

#[test]
fn only_tasks_running_in_the_background_become_activities() {
    use sage_acp_protocol::intent::session_event::SessionActivityState;
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let mut feed = |frame: Value| bridge.inbound(&frame).unwrap().session;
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
    let [SessionScopedEvent::Activity(row)] = &background[..] else {
        panic!("{background:?}")
    };
    assert_eq!(
        (
            row.kind.as_str(),
            row.label.as_str(),
            row.state,
            row.stoppable
        ),
        (
            "backgroundTask",
            "Serve the docs",
            SessionActivityState::Running,
            true
        )
    );

    feed(
        json!({"type":"system","subtype":"task_started","task_id":"f2","tool_use_id":"toolu_g",
        "description":"Watch the tests","is_backgrounded":false}),
    );
    let moved = feed(
        json!({"type":"system","subtype":"task_updated","task_id":"f2","patch":{"is_backgrounded":true}}),
    );
    let [SessionScopedEvent::Activity(row)] = &moved[..] else {
        panic!("{moved:?}")
    };
    assert_eq!(
        (row.label.as_str(), row.state),
        ("Watch the tests", SessionActivityState::Running)
    );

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
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let output = bridge
        .inbound(
            &json!({"type":"system","subtype":"local_command_output","content":"Total cost: $0.12"}),
        )
        .unwrap();
    assert!(matches!(
        &output.events[..],
        [BridgeEvent::Text { text, .. }] if text == "Total cost: $0.12"
    ));
    let commands = bridge
        .inbound(&json!({"type":"system","subtype":"commands_changed","commands":[{"name":"deploy","description":"Ship it","argumentHint":""}]}))
        .unwrap();
    let [BridgeEvent::CommandsUpdated(listed)] = &commands.events[..] else {
        panic!("expected CommandsUpdated: {:?}", commands.events);
    };
    assert_eq!(listed[0].name, "deploy");
}

#[test]
fn a_command_whose_running_row_is_removed_is_not_listed() {
    let mut bridge = initialized();
    let commands = bridge
        .inbound(
            &json!({"type":"system","subtype":"commands_changed","commands":[
                {"name":"agents","description":"(removed) Ask Claude to create/manage subagents","argumentHint":"","builtin":true},
                {"name":"agents","description":"Project agents skill","argumentHint":""},
                {"name":"mcp","description":"Manage MCP servers","argumentHint":"","builtin":true},
                {"name":"notes","description":"Old notes","argumentHint":""},
                {"name":"notes","description":"(removed) shadowed row","argumentHint":""},
            ]}),
        )
        .unwrap();
    let [BridgeEvent::CommandsUpdated(listed)] = &commands.events[..] else {
        panic!("expected CommandsUpdated");
    };
    let descriptions: Vec<_> = listed.iter().map(|c| c.description.as_str()).collect();
    assert_eq!(
        descriptions,
        ["Manage MCP servers", "Old notes", "(removed) shadowed row"]
    );
}

#[test]
fn commands_sharing_a_name_list_the_row_that_runs() {
    let mut bridge = initialized();
    let commands = bridge
        .inbound(
            &json!({"type":"system","subtype":"commands_changed","commands":[
                {"name":"review","description":"Project review","argumentHint":""},
                {"name":"review","description":"Review a PR","argumentHint":"<pr>","builtin":true},
                {"name":"deploy","description":"Ship it","argumentHint":"","aliases":["ship"]},
                {"name":"deploy","description":"Other deploy","argumentHint":""},
                {"name":"cost","description":"Cost","argumentHint":"","builtin":true,"aliases":["usage"]},
                {"name":"cost","description":"Later cost","argumentHint":"","builtin":true},
            ]}),
        )
        .unwrap();
    let BridgeEvent::CommandsUpdated(parsed) = &commands.events[0] else {
        panic!("expected CommandsUpdated");
    };
    let mut listed = crate::acp::slash_commands::CommandList::default();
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
    use crate::acp::goal::NativeRpcReply;
    use sage_acp_protocol::session_control::SessionControl;
    let mut bridge = initialized();
    const TURN: &str = "turn-6f9619ff-8b86-4011-b42d-00cf4fc964ff";
    let p = Prompt::new("prompt", "hi").unwrap();
    let user = bridge
        .outbound(BridgeCommand::Prompt {
            client_request_id: "3".into(),
            prompt: &p,
            capabilities: None,
            message_id: Some(TURN),
        })
        .unwrap();
    assert_eq!(user["uuid"], "6f9619ff-8b86-4011-b42d-00cf4fc964ff");
    let undo = SessionControl::UndoTurn {
        turn_id: sage_acp_protocol::contract::SageTurnId::parse(TURN).unwrap(),
    };
    let rewind = bridge.session_control(&undo).unwrap();
    assert_eq!(rewind["request"]["subtype"], "rewind_files");
    assert_eq!(
        rewind["request"]["user_message_id"],
        "6f9619ff-8b86-4011-b42d-00cf4fc964ff"
    );
    assert!(bridge.controlling());
    assert_eq!(bridge.session_control(&undo), Err(BridgeError::Capacity));
    let done = bridge
        .inbound(&success(
            &rewind,
            json!({"canRewind":true,"filesChanged":["a.rs","b.rs"]}),
        ))
        .unwrap();
    assert!(
        matches!(&done.native, Some(NativeRpcReply::Controlled(Some(text))) if text.as_str() == "Restored 2 files")
    );
    assert!(!bridge.controlling());
    let rewind = bridge.session_control(&undo).unwrap();
    let refused = bridge
        .inbound(&success(
            &rewind,
            json!({"canRewind":false,"error":"No file checkpoint found for this message."}),
        ))
        .unwrap();
    assert!(
        matches!(&refused.native, Some(NativeRpcReply::ControlRefused(Some(text)))
        if text.as_str() == "No file checkpoint found for this message.")
    );
    let stop = bridge
        .session_control(&SessionControl::StopActivity {
            activity_id: sage_acp_protocol::intent::ExternalId::new("activityId", "task:task-7")
                .unwrap(),
        })
        .unwrap();
    assert_eq!(
        stop["request"],
        json!({"subtype":"stop_task","task_id":"task-7"})
    );
    let failed = bridge
        .inbound(&json!({"type":"control_response","response":{"subtype":"error","request_id":stop["request_id"],"error":"No task with that id"}}))
        .unwrap();
    assert!(failed.events.is_empty());
    assert!(
        matches!(&failed.native, Some(NativeRpcReply::ControlRefused(Some(text))) if text.as_str() == "No task with that id")
    );
    assert_eq!(
        bridge.session_control(&SessionControl::UndoTurn {
            turn_id: sage_acp_protocol::contract::SageTurnId::parse("turn-legacy").unwrap(),
        }),
        Err(BridgeError::Unsupported)
    );
}

#[test]
fn mcp_servers_are_listed_and_reconnected_one_control_at_a_time() {
    use crate::acp::{goal::NativeRpcReply, mcp::inventory::McpConnection};
    use sage_acp_protocol::{contract::RequiredText, session_control::SessionControl};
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
    let listed = bridge
        .inbound(&success(
            &list,
            json!({"mcpServers": [{"name": "linear", "status": "failed", "error": "timed out",
                "config": {"type": "http", "url": "https://mcp.linear.app/mcp", "headers": {"x": "y"}}}]}),
        ))
        .unwrap();
    assert!(listed.events.is_empty());
    let Some(NativeRpcReply::McpServers(inventory)) = listed.native else {
        panic!("a server list")
    };
    assert_eq!(inventory.servers[0].connection, McpConnection::Failed);
    assert!(!bridge.controlling());
    let again = bridge.session_control(&reconnect).unwrap();
    assert_eq!(
        again["request"],
        json!({"subtype": "mcp_reconnect", "serverName": "linear"})
    );
    let refused = bridge
        .inbound(
            &json!({"type":"control_response","response":{"subtype":"error",
            "request_id":again["request_id"],"error":"Server not found: linear"}}),
        )
        .unwrap();
    assert!(
        matches!(&refused.native, Some(NativeRpcReply::ControlRefused(Some(text))) if text.as_str() == "Server not found: linear")
    );
    let again = bridge.session_control(&reconnect).unwrap();
    let done = bridge.inbound(&success(&again, json!({}))).unwrap();
    assert_eq!(done.native, Some(NativeRpcReply::Controlled(None)));
    let list = bridge
        .session_control(&SessionControl::ReadMcpServers)
        .unwrap();
    let odd = bridge
        .inbound(&success(&list, json!({"servers": []})))
        .unwrap();
    assert_eq!(odd.native, Some(NativeRpcReply::Rejected));
    for control in [
        SessionControl::ReloadMcpServers,
        SessionControl::SignInMcpServer {
            name: RequiredText::new("serverName", "linear").unwrap(),
        },
    ] {
        assert_eq!(
            bridge.session_control(&control),
            Err(BridgeError::Unsupported)
        );
    }
}

#[test]
fn an_abandoned_mcp_list_frees_the_session_and_its_late_reply_is_dropped() {
    use sage_acp_protocol::session_control::SessionControl;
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
    assert_eq!(
        bridge.session_control(&SessionControl::ReadMcpServers),
        Err(BridgeError::Capacity)
    );
    let late = bridge
        .inbound(&success(&abandoned[0], json!({"mcpServers": []})))
        .unwrap();
    assert_eq!(late, Inbound::default());
    let late = bridge
        .inbound(
            &json!({"type":"control_response","response":{"subtype":"error",
            "request_id":abandoned[1]["request_id"],"error":"too large"}}),
        )
        .unwrap();
    assert_eq!(late, Inbound::default());
    assert!(
        bridge
            .session_control(&SessionControl::ReadMcpServers)
            .is_ok()
    );
}

#[test]
fn an_abandoned_reconnect_frees_the_session_and_counts_toward_the_bound() {
    use sage_acp_protocol::{contract::RequiredText, session_control::SessionControl};
    let mut bridge = initialized();
    let reconnect = SessionControl::ReconnectMcpServer {
        name: RequiredText::new("serverName", "linear").unwrap(),
    };
    let mut abandoned = Vec::new();
    for _ in 0..4 {
        abandoned.push(bridge.session_control(&reconnect).unwrap());
        bridge.abandon_passive_requests();
        assert!(
            !bridge.controlling(),
            "an abandoned reconnect holds nothing"
        );
    }
    assert_eq!(
        bridge.session_control(&reconnect),
        Err(BridgeError::Capacity)
    );
    assert_eq!(
        bridge.session_control(&SessionControl::ReadMcpServers),
        Err(BridgeError::Capacity)
    );
    let late = bridge.inbound(&success(&abandoned[0], json!({}))).unwrap();
    assert_eq!(late, Inbound::default());
    assert!(bridge.session_control(&reconnect).is_ok());
}

#[test]
fn an_at_mention_reaches_claude_code_as_context_or_a_path_mention() {
    let dir = std::env::temp_dir().join(format!("sage-mention-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.rs");
    std::fs::write(&file, "fn a() {}\n").unwrap();
    let workspace = sage_workspace::Workspace::open("project", "r1", &dir).unwrap();
    let root = [MentionRoot {
        workspace,
        name: "project".into(),
    }];
    let caps = caps();
    for embed in [true, false] {
        let mut p = Prompt::new("prompt", "see @a.rs").unwrap();
        p.mentions = resolve(&["a.rs".to_owned()], &root, embed, 100_000);
        let mut bridge = initialized();
        let user = bridge
            .outbound(BridgeCommand::Prompt {
                client_request_id: "3".into(),
                prompt: &p,
                capabilities: Some(&caps),
                message_id: None,
            })
            .unwrap();
        let text = user["message"]["content"][1]["text"].as_str().unwrap();
        if embed {
            assert!(text.contains("<context ref="), "{text}");
            assert!(text.contains("fn a() {}"), "{text}");
        } else {
            assert!(text.starts_with('@') && text.ends_with("a.rs"), "{text}");
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_mentioned_credential_file_is_named_but_not_handed_to_claude_code() {
    let dir = std::env::temp_dir().join(format!("sage-secret-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(".env"), "KEY=val\n").unwrap();
    let workspace = sage_workspace::Workspace::open("project", "r1", &dir).unwrap();
    let root = [MentionRoot {
        workspace,
        name: "project".into(),
    }];
    let caps = caps();
    let mut p = Prompt::new("prompt", "see @.env").unwrap();
    p.mentions = resolve(&[".env".to_owned()], &root, false, 100_000);
    let mut bridge = initialized();
    let user = bridge
        .outbound(BridgeCommand::Prompt {
            client_request_id: "3".into(),
            prompt: &p,
            capabilities: Some(&caps),
            message_id: None,
        })
        .unwrap();
    let text = user["message"]["content"][1]["text"].as_str().unwrap();
    assert!(!text.contains('@'), "{text}");
    assert!(text.contains("Not attached"), "{text}");
    let _ = std::fs::remove_dir_all(dir);
}

fn lifecycle(uuid: &str, state: &str) -> Value {
    json!({"type":"command_lifecycle","command_uuid":uuid,"state":state,"uuid":"e1","session_id":SESSION})
}

fn prompt_taken_up(bridge: &mut SdkBridge, id: u64) {
    let uuid = uuid::Uuid::new_v4().to_string();
    let msg_id = format!("turn-{uuid}");
    let p = Prompt::new("prompt", "hi").unwrap();
    bridge
        .outbound(BridgeCommand::Prompt {
            client_request_id: id.to_string(),
            prompt: &p,
            capabilities: None,
            message_id: Some(&msg_id),
        })
        .unwrap();
    bridge.inbound(&lifecycle(&uuid, "queued")).unwrap();
    bridge.inbound(&lifecycle(&uuid, "started")).unwrap();
}

#[test]
fn a_message_sent_mid_turn_is_queued_and_the_turn_ends_after_it_runs() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let (user, uuid) = bridge.steer("also check the tests").unwrap();
    assert_eq!(user["type"], "user");
    assert_eq!(user["uuid"], uuid.as_str());
    assert_eq!(
        user["message"]["content"],
        json!([{"type":"text","text":"also check the tests"}])
    );
    let queued = bridge.inbound(&lifecycle(&uuid, "queued")).unwrap();
    assert_eq!(queued.steers, [(uuid.clone(), true)]);

    let first = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":1}}))
        .unwrap();
    assert!(!ended(&first) && first.events.is_empty());
    bridge.inbound(&lifecycle(&uuid, "started")).unwrap();
    let chunk = bridge
        .inbound(&json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Checked"}}}))
        .unwrap();
    assert!(matches!(
        &chunk.events[..],
        [BridgeEvent::Text { text, .. }] if text == "Checked"
    ));
    let last = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":2}}))
        .unwrap();
    assert!(ended(&last));
    assert!(last.steers.is_empty());
    assert!(
        bridge
            .inbound(&lifecycle(&uuid, "completed"))
            .unwrap()
            .events
            .is_empty()
    );
}

#[test]
fn a_message_taken_up_at_a_tool_boundary_ends_with_the_one_result() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let (_, uuid) = bridge.steer("stop after this").unwrap();
    bridge.inbound(&lifecycle(&uuid, "queued")).unwrap();
    let started = bridge.inbound(&lifecycle(&uuid, "started")).unwrap();
    assert_eq!(started.steers, [(uuid.clone(), true)]);
    bridge.inbound(&lifecycle(&uuid, "completed")).unwrap();
    let result = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{}}))
        .unwrap();
    assert!(ended(&result));
}

#[test]
fn a_build_that_reports_no_lifecycle_ends_the_turn_on_its_result() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    bridge.steer("later").unwrap();
    let result = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{}}))
        .unwrap();
    assert!(ended(&result), "nothing would ever say the message ran");
}

#[test]
fn a_held_turn_ends_when_its_waiting_message_is_dropped() {
    let mut bridge = initialized();
    prompt_taken_up(&mut bridge, 3);
    let (_, uuid) = bridge.steer("later").unwrap();
    let first = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{}}))
        .unwrap();
    assert!(!ended(&first));
    let dropped = bridge.inbound(&lifecycle(&uuid, "cancelled")).unwrap();
    assert_eq!(dropped.steers, [(uuid, false)]);
    assert!(ended(&dropped));
}

#[test]
fn stopping_withdraws_waiting_messages_before_interrupting() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let (_, first) = bridge.steer("one").unwrap();
    let (_, second) = bridge.steer("two").unwrap();
    let cancel = bridge.outbound(BridgeCommand::Cancel).unwrap();
    assert_eq!(
        cancel["request"],
        json!({"subtype":"cancel_async_message","message_uuid":first})
    );
    assert!(
        bridge.steer("three").is_err(),
        "nothing joins a stopping turn"
    );
    let next = bridge
        .inbound(&success(&cancel, json!({"cancelled":true})))
        .unwrap();
    assert_eq!(next.steers, [(first, false)]);
    assert_eq!(
        next.replies[0]["request"],
        json!({"subtype":"cancel_async_message","message_uuid":second})
    );
    let next = bridge
        .inbound(&json!({"type":"control_response","response":{"subtype":"error","request_id":next.replies[0]["request_id"],"error":"not queued"}}))
        .unwrap();
    assert_eq!(next.steers, [(second, false)]);
    let interrupt = &next.replies[0];
    assert_eq!(interrupt["request"]["subtype"], "interrupt");
    bridge
        .inbound(&success(interrupt, json!({"still_queued":[]})))
        .unwrap();
    let result = bridge
        .inbound(
            &json!({"type":"result","subtype":"error_during_execution","is_error":true,"usage":{}}),
        )
        .unwrap();
    assert_eq!(turn_end(&result, 3), Some(&TurnOutcome::Cancelled));
}

#[test]
fn a_message_needs_a_running_turn_and_an_unsent_one_is_forgotten() {
    let mut bridge = initialized();
    assert!(bridge.steer("idle").is_err());
    prompt(&mut bridge, 3);
    let (_, uuid) = bridge.steer("never written").unwrap();
    bridge.undo(&Sent::Steer(uuid));
    let result = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{}}))
        .unwrap();
    assert!(ended(&result));
}

#[test]
fn stopping_while_a_run_end_is_held_ends_the_turn_once_the_message_is_withdrawn() {
    let mut bridge = initialized();
    prompt_taken_up(&mut bridge, 3);
    let (_, uuid) = bridge.steer("later").unwrap();
    let first = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{}}))
        .unwrap();
    assert!(!ended(&first));
    let cancel = bridge.outbound(BridgeCommand::Cancel).unwrap();
    let withdrawn = bridge
        .inbound(&success(&cancel, json!({"cancelled":true})))
        .unwrap();
    assert_eq!(withdrawn.steers, [(uuid, false)]);
    assert!(
        withdrawn.replies.is_empty(),
        "Claude Code is idle; nothing to interrupt"
    );
    assert_eq!(turn_end(&withdrawn, 3), Some(&TurnOutcome::Cancelled));
}

#[test]
fn a_late_withdrawal_reply_never_interrupts_the_next_turn() {
    let mut bridge = initialized();
    prompt_taken_up(&mut bridge, 3);
    bridge.steer("later").unwrap();
    let cancel = bridge.outbound(BridgeCommand::Cancel).unwrap();
    let end = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{}}))
        .unwrap();
    assert!(!ended(&end));
    let answered = bridge
        .inbound(&success(&cancel, json!({"cancelled":true})))
        .unwrap();
    assert!(answered.replies.is_empty());
    assert_eq!(turn_end(&answered, 3), Some(&TurnOutcome::Cancelled));
    prompt(&mut bridge, 4);
    let next = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{}}))
        .unwrap();
    assert_eq!(turn_end(&next, 4), Some(&TurnOutcome::Completed));
}

#[test]
fn a_message_taken_up_while_its_withdrawal_is_in_flight_is_interrupted_in_its_turn() {
    let mut bridge = initialized();
    prompt_taken_up(&mut bridge, 3);
    let (_, uuid) = bridge.steer("later").unwrap();
    let cancel = bridge.outbound(BridgeCommand::Cancel).unwrap();
    let first = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{}}))
        .unwrap();
    assert!(!ended(&first));
    let started = bridge.inbound(&lifecycle(&uuid, "started")).unwrap();
    assert_eq!(started.replies[0]["request"]["subtype"], "interrupt");
    let reply = bridge
        .inbound(&success(&cancel, json!({"cancelled":false})))
        .unwrap();
    assert!(reply.replies.is_empty(), "one interrupt is enough");
    let end = bridge
        .inbound(
            &json!({"type":"result","subtype":"error_during_execution","is_error":true,"usage":{}}),
        )
        .unwrap();
    assert_eq!(turn_end(&end, 3), Some(&TurnOutcome::Cancelled));
}

#[test]
fn a_fork_answers_once_claude_code_replies_and_never_mid_turn() {
    const REPLY: &str = "1c8e7d9f-4d2b-4a8f-8b62-3a7e9d2f5ca1";
    let config = std::env::temp_dir().join(format!("sage-sdk-fork-{}", uuid::Uuid::new_v4()));
    let project = config.join("projects").join("-w");
    std::fs::create_dir_all(&project).unwrap();
    let mut bridge = initialized();
    let sdk = bridge.fork(Some(config.clone())).unwrap();
    assert_eq!(sdk["request"]["subtype"], "get_settings");
    assert!(bridge.controlling());
    std::fs::write(
        project.join(format!("{SESSION}.jsonl")),
        json!({"type":"assistant","uuid":REPLY,"isSidechain":false}).to_string(),
    )
    .unwrap();
    let reply = bridge.inbound(&success(&sdk, json!({}))).unwrap();
    let Some(crate::acp::goal::NativeRpcReply::Forked(id)) = reply.native else {
        panic!("forked: {:?}", reply.native);
    };
    let fork = crate::acp::bindings::claude::sdk::fork::Fork::parse(id.as_str()).unwrap();
    assert_eq!((fork.source.as_str(), fork.at.as_str()), (SESSION, REPLY));
    let sdk = bridge.fork(None).unwrap();
    let reply = bridge.inbound(&success(&sdk, json!({}))).unwrap();
    assert_eq!(
        reply.native,
        Some(crate::acp::goal::NativeRpcReply::Rejected)
    );
    let sdk = bridge.fork(Some(config.clone())).unwrap();
    let reply = bridge
        .inbound(&json!({"type":"control_response","response":{"subtype":"error","request_id":sdk["request_id"],"error":"gone"}}))
        .unwrap();
    assert_eq!(
        reply.native,
        Some(crate::acp::goal::NativeRpcReply::Rejected)
    );
    prompt(&mut bridge, 3);
    assert!(bridge.fork(None).is_err());
    let _ = std::fs::remove_dir_all(config);
}

#[test]
fn answer_text_on_either_side_of_a_tool_call_stays_two_items() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let text = |bridge: &mut SdkBridge, message: &str, text: &str| {
        bridge
            .inbound(&json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"message_start","message":{"id":message}}}))
            .unwrap();
        let chunk = bridge
            .inbound(&json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}}))
            .unwrap();
        match &chunk.events[0] {
            BridgeEvent::Text {
                item_id: Some(id), ..
            } => id.clone(),
            other => panic!("expected Text with id: {other:?}"),
        }
    };
    let before = text(&mut bridge, "msg_a", "File exists.");
    let after = text(&mut bridge, "msg_b", "I added a line.");
    assert_eq!(before, "msg_a:0");
    assert_eq!(after, "msg_b:0");

    let delta = |bridge: &mut SdkBridge, index: u64, text: &str| {
        let chunk = bridge
            .inbound(&json!({"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","index":index,"delta":{"type":"text_delta","text":text}}}))
            .unwrap();
        match &chunk.events[0] {
            BridgeEvent::Text {
                item_id: Some(id), ..
            } => id.clone(),
            other => panic!("expected Text with id: {other:?}"),
        }
    };
    assert_eq!(delta(&mut bridge, 0, " More."), "msg_b:0");
    assert_eq!(delta(&mut bridge, 2, "Second block."), "msg_b:2");
    assert_eq!(delta(&mut bridge, 2, " Continued."), "msg_b:2");

    let unstreamed = bridge
        .inbound(
            &json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"msg_c","content":[
                {"type":"text","text":"Signed out."},
            ]}}),
        )
        .unwrap();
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
    let init = bridge
        .inbound(&json!({
            "type": "system",
            "subtype": "init",
            "session_id": SESSION,
            "mcp_servers": [{"name": "linear", "status": "needs-auth"}],
            "plugin_errors": [{"plugin": "lint", "message": "manifest missing"}],
        }))
        .unwrap();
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

    let limit = bridge
        .inbound(&json!({
            "type": "rate_limit_event",
            "rate_limit_info": {
                "status": "allowed_warning",
                "rateLimitType": "five_hour",
                "utilization": 0.55,
                "resetsAt": 1_795_600_000
            }
        }))
        .unwrap();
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
    let err = bridge
        .inbound(&json!({
            "type": "result",
            "subtype": "error_during_execution",
            "is_error": true,
            "result": r#"API Error: 401 {"type":"error","error":{"type":"authentication_error","message":"Invalid API key"}}"#,
            "total_cost_usd": 0.015,
            "modelUsage": {
                "claude-sonnet-4-5": {
                    "inputTokens": 120,
                    "outputTokens": 45,
                    "cacheReadInputTokens": 300,
                    "cacheCreationInputTokens": 10,
                    "costUSD": 0.015,
                    "contextWindow": 200000
                }
            }
        }))
        .unwrap();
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

#[test]
fn cumulative_claude_result_cost_and_model_usage_emit_per_turn_deltas() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let first = bridge
        .inbound(&json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "total_cost_usd": 0.10,
            "usage": {"input_tokens": 100, "output_tokens": 50, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0},
            "modelUsage": {
                "claude-sonnet-4-5": {
                    "inputTokens": 100,
                    "outputTokens": 50,
                    "cacheReadInputTokens": 200,
                    "cacheCreationInputTokens": 0,
                    "costUSD": 0.10
                }
            }
        }))
        .unwrap();
    let spend_1 = first
        .events
        .iter()
        .find_map(|ev| match ev {
            BridgeEvent::TurnSpend(spend) => Some(spend),
            _ => None,
        })
        .expect("turn 1 spend");
    assert_eq!(spend_1.cost_micros, Some(100_000));
    assert_eq!(spend_1.input_tokens, 100);
    assert_eq!(spend_1.cache_read_tokens, 200);

    // Second turn carries cumulative totals (0.25 USD, 260 input, 500 cache_read).
    prompt(&mut bridge, 4);
    let second = bridge
        .inbound(&json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "total_cost_usd": 0.25,
            "usage": {"input_tokens": 120, "output_tokens": 70, "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0},
            "modelUsage": {
                "claude-sonnet-4-5": {
                    "inputTokens": 260,
                    "outputTokens": 120,
                    "cacheReadInputTokens": 500,
                    "cacheCreationInputTokens": 0,
                    "costUSD": 0.25
                }
            }
        }))
        .unwrap();
    let spend_2 = second
        .events
        .iter()
        .find_map(|ev| match ev {
            BridgeEvent::TurnSpend(spend) => Some(spend),
            _ => None,
        })
        .expect("turn 2 spend");
    // Delta is 0.15 USD (not cumulative 0.25 USD!), and includes subagent delta (160 in, 300 cache_read).
    assert_eq!(spend_2.cost_micros, Some(150_000));
    assert_eq!(spend_2.input_tokens, 160);
    assert_eq!(spend_2.output_tokens, 70);
    assert_eq!(spend_2.cache_read_tokens, 300);
}

#[test]
fn server_tool_use_and_ambient_housekeeping_tasks_are_handled_accurately() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    let server_tools = bridge
        .inbound(&json!({
            "type": "assistant",
            "message": {
                "id": "msg_srv_1",
                "content": [
                    { "type": "server_tool_use", "id": "srvu_1", "name": "web_search", "input": { "query": "rust serde" } },
                    { "type": "web_search_tool_result", "tool_use_id": "srvu_1", "content": [{ "type": "text", "text": "Found docs" }] }
                ]
            }
        }))
        .unwrap();
    assert!(server_tools.events.iter().any(|ev| matches!(
        ev,
        BridgeEvent::ToolStart { id, name, .. } if id == "srvu_1" && name == "web_search"
    )));
    assert!(server_tools.events.iter().any(|ev| matches!(
        ev,
        BridgeEvent::ToolFinish { id, failed: false, text: Some(t), .. } if id == "srvu_1" && t == "Found docs"
    )));

    // Ambient and skip_transcript housekeeping tasks must never leak into session activities.
    let ambient = bridge
        .inbound(&json!({
            "type": "system",
            "subtype": "task_started",
            "task_id": "amb_1",
            "description": "Internal index refresh",
            "ambient": true
        }))
        .unwrap();
    assert!(ambient.session.is_empty());
    let skipped = bridge
        .inbound(&json!({
            "type": "system",
            "subtype": "task_started",
            "task_id": "skip_1",
            "description": "Hidden task",
            "skip_transcript": true
        }))
        .unwrap();
    assert!(skipped.session.is_empty());
}
