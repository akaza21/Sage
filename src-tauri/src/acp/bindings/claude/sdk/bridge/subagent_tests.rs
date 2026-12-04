use serde_json::{Value, json};

use super::tests::{initialized, prompt};
use super::*;
use crate::acp::bindings::claude::OPEN_CHILDREN;
use sage_acp_protocol::permissions::PermissionDecision;

fn spawn(bridge: &mut SdkBridge, id: &str) -> Vec<BridgeChildEvent> {
    bridge
        .inbound(&json!({"type":"assistant","message":{"id":format!("m-{id}"),"content":[
            {"type":"tool_use","id":id,"name":"Agent","input":{"description":"Look around","prompt":"Look"}}]}}))
        .unwrap()
        .children
}

fn tool_result(bridge: &mut SdkBridge, id: &str, output: Value) -> Vec<BridgeChildEvent> {
    bridge
        .inbound(&json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":id,"content":"Async agent launched successfully."}]},
            "tool_use_result":output}))
        .unwrap()
        .children
}

fn task(bridge: &mut SdkBridge, frame: Value) -> Vec<BridgeChildEvent> {
    bridge.inbound(&frame).unwrap().children
}

fn launched(agent: &str) -> Value {
    json!({"status":"async_launched","agentId":agent,"description":"Look around","prompt":"Look"})
}

fn notification(task_id: &str, tool_use_id: Option<&str>, status: &str) -> Value {
    let mut frame = json!({"type":"system","subtype":"task_notification","task_id":task_id,
        "status":status,"output_file":"","summary":"Done"});
    if let Some(id) = tool_use_id {
        frame["tool_use_id"] = id.into();
    }
    frame
}

fn ended(events: &[BridgeChildEvent]) -> Vec<(&str, ChildOutcome)> {
    events
        .iter()
        .filter_map(|event| match event {
            BridgeChildEvent::Ended { key, outcome } => Some((key.as_str(), *outcome)),
            _ => None,
        })
        .collect()
}

fn finish(bridge: &mut SdkBridge) -> Vec<BridgeChildEvent> {
    task(
        bridge,
        json!({"type":"result","subtype":"success","is_error":false,"usage":{}}),
    )
}

#[test]
fn ctrl_b_backgrounding_keeps_a_running_subagent_open_past_its_result_and_turn() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    spawn(&mut bridge, "toolu_a");
    task(
        &mut bridge,
        json!({"type":"system","subtype":"task_started","task_id":"t1","tool_use_id":"toolu_a",
            "description":"Look around","is_backgrounded":false}),
    );
    task(
        &mut bridge,
        json!({"type":"system","subtype":"task_updated","task_id":"t1","patch":{"is_backgrounded":true}}),
    );
    let result = tool_result(&mut bridge, "toolu_a", json!({"status":"backgrounded"}));
    assert_eq!(ended(&result), []);
    assert_eq!(ended(&finish(&mut bridge)), []);
    let settled = task(&mut bridge, notification("t1", None, "failed"));
    assert_eq!(ended(&settled), [("toolu_a", ChildOutcome::Failed)]);
}

#[test]
fn a_notification_naming_only_the_task_settles_a_subagent_launched_in_the_background() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    spawn(&mut bridge, "toolu_a");
    spawn(&mut bridge, "toolu_b");
    tool_result(&mut bridge, "toolu_a", launched("agent-a"));
    tool_result(&mut bridge, "toolu_b", launched("agent-b"));
    finish(&mut bridge);
    // No task_started ever arrived, so only the launch names the task.
    let settled = task(&mut bridge, notification("agent-b", None, "completed"));
    assert_eq!(ended(&settled), [("toolu_b", ChildOutcome::Completed)]);
    // A subagent's own frames name its task too.
    bridge
        .inbound(
            &json!({"type":"assistant","parent_tool_use_id":"toolu_a","agent_id":"agent-a",
            "uuid":"u1","message":{"id":"s1","content":[{"type":"text","text":"Still looking"}]}}),
        )
        .unwrap();
    let settled = task(&mut bridge, notification("agent-a", None, "stopped"));
    assert_eq!(ended(&settled), [("toolu_a", ChildOutcome::Stopped)]);
    assert_eq!(
        ended(&task(
            &mut bridge,
            notification("unknown", None, "completed")
        )),
        []
    );
}

#[test]
fn interrupting_the_parent_turn_stops_foreground_subagents_but_not_background_ones() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    spawn(&mut bridge, "toolu_bg");
    tool_result(&mut bridge, "toolu_bg", launched("agent-bg"));
    spawn(&mut bridge, "toolu_fg");
    let interrupt = bridge.outbound(BridgeCommand::Cancel).unwrap();
    bridge
        .inbound(
            &json!({"type":"control_response","response":{"subtype":"success",
            "request_id":interrupt["request_id"],"response":{}}}),
        )
        .unwrap();
    let cancelled = bridge
        .inbound(
            &json!({"type":"result","subtype":"error_during_execution","is_error":true,"usage":{}}),
        )
        .unwrap();
    assert!(matches!(
        &cancelled.events[..],
        [
            ..,
            BridgeEvent::TurnEnd {
                outcome: TurnOutcome::Cancelled,
                ..
            }
        ]
    ));
    assert_eq!(
        ended(&cancelled.children),
        [("toolu_fg", ChildOutcome::Stopped)]
    );
    let settled = task(&mut bridge, notification("agent-bg", None, "completed"));
    assert_eq!(ended(&settled), [("toolu_bg", ChildOutcome::Completed)]);
}

#[test]
fn held_background_subagents_count_against_the_open_transcript_cap_until_they_settle() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    for index in 0..OPEN_CHILDREN {
        let id = format!("toolu_{index}");
        spawn(&mut bridge, &id);
        tool_result(&mut bridge, &id, launched(&format!("agent-{index}")));
    }
    finish(&mut bridge);
    prompt(&mut bridge, 4);
    let over = spawn(&mut bridge, "toolu_over");
    assert!(
        over.is_empty(),
        "past the cap it stays a tool row: {over:?}"
    );
    task(&mut bridge, notification("agent-0", None, "completed"));
    let room = spawn(&mut bridge, "toolu_next");
    assert!(
        matches!(&room[..], [BridgeChildEvent::Spawned { key, .. }] if key == "toolu_next"),
        "{room:?}"
    );
}

const BACKGROUND_TOOL: &str = "toolu_make";

fn child_status(events: &[BridgeChildEvent], id: &str) -> Option<&'static str> {
    events.iter().find_map(|event| match event {
        BridgeChildEvent::ToolStart { id: tid, .. } if tid == id => Some("in_progress"),
        BridgeChildEvent::ToolFinish {
            id: tid, failed, ..
        } if tid == id => Some(if *failed { "failed" } else { "completed" }),
        _ => None,
    })
}

fn answer_background_tool(bridge: &mut SdkBridge, allow: bool) -> &'static str {
    answer_background_tool_in_order(bridge, allow, true)
}

fn subagent_tool_row(bridge: &mut SdkBridge) {
    bridge
        .inbound(&json!({"type":"assistant","parent_tool_use_id":"toolu_a","message":{"id":"m-sub",
            "content":[{"type":"tool_use","id":BACKGROUND_TOOL,"name":"Bash","input":{"command":"make"}}]}}))
        .unwrap();
}

fn answer_background_tool_in_order(
    bridge: &mut SdkBridge,
    allow: bool,
    row_first: bool,
) -> &'static str {
    prompt(bridge, 3);
    spawn(bridge, "toolu_a");
    tool_result(bridge, "toolu_a", launched("agent-1"));
    finish(bridge);
    if row_first {
        subagent_tool_row(bridge);
    }
    let ask = bridge
        .inbound(
            &json!({"type":"control_request","request_id":"r7","request":{
            "subtype":"can_use_tool","tool_name":"Bash","tool_use_id":BACKGROUND_TOOL,
            "agent_id":"agent-1","input":{"command":"make"}}}),
        )
        .unwrap();
    assert!(ask.started);
    bridge.adopt("4".into()).unwrap();
    let wire_id = ask
        .events
        .iter()
        .find_map(|event| match event {
            BridgeEvent::PermissionAsk(a) => Some(a.wire_id.clone()),
            _ => None,
        })
        .unwrap();
    let decision = if allow {
        PermissionDecision::AllowOnce
    } else {
        PermissionDecision::Deny(None)
    };
    let answer = bridge
        .outbound(BridgeCommand::ResolvePermission {
            wire_id: &wire_id,
            decision: &decision,
        })
        .unwrap();
    let request = answer["response"]["request_id"].as_str().unwrap();
    bridge.delivered(&Sent::Answer(request.to_owned()));
    let ended = bridge
        .settled_turn_end()
        .expect("the card's turn ends once answered");
    if !row_first {
        subagent_tool_row(bridge);
    }
    assert!(ended.events.iter().any(|event| matches!(
        event,
        BridgeEvent::TurnEnd { client_request_id, .. } if client_request_id == "4"
    )));
    row_status(&ended, BACKGROUND_TOOL).expect("the turn closes the card's row itself")
}

fn allow_background_tool(bridge: &mut SdkBridge) {
    assert_eq!(
        answer_background_tool(bridge, true),
        "completed",
        "the card's row ends with the approval it carried"
    );
}

#[test]
fn a_declined_background_tool_fails_the_cards_row() {
    let mut bridge = initialized();
    assert_eq!(answer_background_tool(&mut bridge, false), "failed");
}

#[test]
fn an_approval_asked_before_its_subagent_reports_the_tool_still_completes_the_cards_row() {
    let mut bridge = initialized();
    assert_eq!(
        answer_background_tool_in_order(&mut bridge, true, false),
        "completed"
    );
}

#[test]
fn an_allowed_background_tool_frees_the_composer_and_its_later_result_completes_its_row() {
    let mut bridge = initialized();
    allow_background_tool(&mut bridge);
    prompt(&mut bridge, 5);
    finish(&mut bridge);
    let ran = bridge
        .inbound(
            &json!({"type":"user","parent_tool_use_id":"toolu_a","message":{"role":"user",
            "content":[{"type":"tool_result","tool_use_id":BACKGROUND_TOOL,"content":"built"}]}}),
        )
        .unwrap();
    assert!(
        ran.events.is_empty(),
        "nothing reaches a parent turn that has ended"
    );
    assert_eq!(
        child_status(&ran.children, BACKGROUND_TOOL),
        Some("completed")
    );
}

#[test]
fn an_allowed_background_tool_that_never_reports_fails_when_its_subagent_ends() {
    let mut bridge = initialized();
    allow_background_tool(&mut bridge);
    let settled = task(
        &mut bridge,
        notification("agent-1", Some("toolu_a"), "completed"),
    );
    assert_eq!(child_status(&settled, BACKGROUND_TOOL), Some("failed"));
    assert_eq!(ended(&settled), [("toolu_a", ChildOutcome::Completed)]);
}

fn answer_in_turn(bridge: &mut SdkBridge, request: Value, allow: bool) {
    let ask = bridge
        .inbound(&json!({"type":"control_request","request_id":"r7","request":request}))
        .unwrap();
    let wire_id = ask
        .events
        .iter()
        .find_map(|event| match event {
            BridgeEvent::PermissionAsk(a) => Some(a.wire_id.clone()),
            _ => None,
        })
        .unwrap();
    let decision = if allow {
        PermissionDecision::AllowOnce
    } else {
        PermissionDecision::Deny(None)
    };
    let answer = bridge
        .outbound(BridgeCommand::ResolvePermission {
            wire_id: &wire_id,
            decision: &decision,
        })
        .unwrap();
    let request = answer["response"]["request_id"].as_str().unwrap();
    bridge.delivered(&Sent::Answer(request.to_owned()));
}

fn row_status(inbound: &Inbound, id: &str) -> Option<&'static str> {
    inbound.events.iter().find_map(|event| match event {
        BridgeEvent::ToolFinish {
            id: tid, failed, ..
        } if tid == id => Some(if *failed { "failed" } else { "completed" }),
        _ => None,
    })
}

#[test]
fn an_allowed_foreground_subagent_tool_that_never_reports_fails_with_the_turn() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    spawn(&mut bridge, "toolu_a");
    subagent_tool_row(&mut bridge);
    answer_in_turn(
        &mut bridge,
        json!({"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":BACKGROUND_TOOL,
            "agent_id":"agent-1","input":{"command":"make"}}),
        true,
    );
    let ended = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{}}))
        .unwrap();
    assert_eq!(row_status(&ended, BACKGROUND_TOOL), Some("failed"));
}

#[test]
fn a_subagent_approval_asked_before_its_agent_id_is_known_completes_the_cards_row() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    spawn(&mut bridge, "toolu_a");
    answer_in_turn(
        &mut bridge,
        json!({"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":BACKGROUND_TOOL,
            "agent_id":"agent-1","input":{"command":"make"}}),
        true,
    );
    tool_result(&mut bridge, "toolu_a", launched("agent-1"));
    let ended = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{}}))
        .unwrap();
    assert_eq!(row_status(&ended, BACKGROUND_TOOL), Some("completed"));
}

#[test]
fn an_allowed_main_agent_tool_that_never_reports_fails_with_the_turn() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    answer_in_turn(
        &mut bridge,
        json!({"subtype":"can_use_tool","tool_name":"Bash","tool_use_id":BACKGROUND_TOOL,
            "input":{"command":"make"}}),
        true,
    );
    let ended = bridge
        .inbound(&json!({"type":"result","subtype":"success","is_error":false,"usage":{}}))
        .unwrap();
    assert_eq!(row_status(&ended, BACKGROUND_TOOL), Some("failed"));
}

#[test]
fn foreground_subagent_tool_result_backfills_final_text_only_when_child_emitted_none() {
    let mut bridge = initialized();
    prompt(&mut bridge, 3);
    spawn(&mut bridge, "toolu_handback");
    let closed = bridge
        .inbound(&json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "toolu_handback",
                    "content": "Security audit complete: zero critical findings."
                }]
            }
        }))
        .unwrap();
    assert!(closed.children.iter().any(|e| matches!(
        e,
        BridgeChildEvent::Text { key, text, .. }
            if key == "toolu_handback" && text == "Security audit complete: zero critical findings."
    )));
    assert_eq!(
        ended(&closed.children),
        [("toolu_handback", ChildOutcome::Completed)]
    );

    spawn(&mut bridge, "toolu_chatty");
    let _ = bridge
        .inbound(&json!({
            "type": "assistant",
            "parent_tool_use_id": "toolu_chatty",
            "uuid": "m-1",
            "message": {
                "role": "assistant",
                "content": [{"type": "text", "text": "Already streamed answer"}]
            }
        }))
        .unwrap();
    let closed2 = bridge
        .inbound(&json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [{
                    "type": "tool_result",
                    "tool_use_id": "toolu_chatty",
                    "content": "Already streamed answer"
                }]
            }
        }))
        .unwrap();
    assert!(
        !closed2
            .children
            .iter()
            .any(|e| matches!(e, BridgeChildEvent::Text { .. })),
        "tool_result must not duplicate text the child already emitted"
    );
}
