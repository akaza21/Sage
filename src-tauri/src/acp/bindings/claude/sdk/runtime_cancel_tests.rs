//! A stopped command and a failed one, with frames shaped as Claude Code
//! 2.1.330 writes them over stream-json.

use super::*;
use sage_acp_protocol::lifecycle::ToolState;

/// Writes a command's frame as the pump does: a mandatory frame (a stop) is
/// committed, then queued and written.
fn written(runtime: &mut ClaudeSdkRuntime, command: AdapterCommand) -> Value {
    let egress = runtime.command(command).unwrap();
    let sdk = serde_json::from_slice(egress.frame().payload()).unwrap();
    if egress.token().is_mandatory() {
        runtime.commit_mandatory_egress(egress.token()).unwrap();
    }
    for resolution in [EgressResolution::Queued, EgressResolution::Written] {
        runtime
            .resolve_egress(egress.token().clone(), resolution)
            .unwrap();
    }
    sdk
}

fn prompt(runtime: &mut ClaudeSdkRuntime, text: &str, client: &str) -> Value {
    written(
        runtime,
        AdapterCommand::Prompt {
            prompt: Prompt::new("prompt", text).unwrap(),
            client_message_id: RequiredText::new("client", client).unwrap(),
            access_mode: sage_acp_protocol::access_mode::SessionAccessMode::Ask,
        },
    )
}

fn lifecycle(user: &Value, state: &str) -> Value {
    json!({"type":"command_lifecycle","command_uuid":user["uuid"],"state":state,"uuid":"l","session_id":"s"})
}

fn bash(id: &str, command: &str) -> Value {
    json!({"type":"assistant","parent_tool_use_id":null,"session_id":"s","message":{"id":"msg_1","type":"message",
        "role":"assistant","content":[{"type":"tool_use","id":id,"name":"Bash","input":{"command":command}}]}})
}

fn tool_result(id: &str, content: &str, tool_use_result: Value, meta: Value) -> Value {
    json!({"type":"user","parent_tool_use_id":null,"session_id":"s","message":{"role":"user","content":[
        {"type":"tool_result","content":content,"is_error":true,"tool_use_id":id}]},
        "tool_use_result":tool_use_result,"tool_result_meta":meta})
}

/// The tool rows' terminal states and exit codes, in order.
fn settled_tools(events: &[AdapterEvent]) -> Vec<(ToolState, Option<i32>)> {
    events
        .iter()
        .filter_map(|event| match event {
            AdapterEvent::Item {
                tool_state: Some(state),
                payload: NormalizedPayload::ToolCall { execution, .. },
                ..
            } if state.is_terminal() => Some((*state, execution.exit_code)),
            _ => None,
        })
        .collect()
}

fn turn_end(events: &[AdapterEvent]) -> Option<TurnState> {
    events.iter().rev().find_map(|event| match event {
        AdapterEvent::Turn { state, .. } if state.is_terminal() => Some(*state),
        _ => None,
    })
}

#[test]
fn a_failed_command_reports_the_exit_code_claude_code_states() {
    let mut runtime = ready();
    let user = prompt(
        &mut runtime,
        "Run the failing script",
        "turn-00000000-0000-4000-8000-000000000001",
    );
    let mut events = Vec::new();
    for sdk in [
        lifecycle(&user, "started"),
        bash("toolu_1", "node fail.js"),
        tool_result(
            "toolu_1",
            "Exit code 3\nboom",
            json!("Error: Exit code 3\nboom"),
            json!([{"id":"toolu_1","permission_decision":{"decision":"accept","source":"user_temporary"}}]),
        ),
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{}}),
        lifecycle(&user, "completed"),
    ] {
        events.extend(feed(&mut runtime, sdk));
    }
    assert_eq!(settled_tools(&events), [(ToolState::Failed, Some(3))]);
    assert_eq!(turn_end(&events), Some(TurnState::Completed));
}

#[test]
fn output_that_merely_mentions_an_exit_code_sets_none() {
    let mut runtime = ready();
    let user = prompt(
        &mut runtime,
        "Run it",
        "turn-00000000-0000-4000-8000-000000000001",
    );
    let mut events = Vec::new();
    for sdk in [
        lifecycle(&user, "started"),
        bash("toolu_1", "make"),
        tool_result(
            "toolu_1",
            "make: *** [all] Error 2\nExit code 2",
            json!("Error: make: *** [all] Error 2"),
            json!([]),
        ),
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","usage":{}}),
    ] {
        events.extend(feed(&mut runtime, sdk));
    }
    assert_eq!(settled_tools(&events), [(ToolState::Failed, None)]);
}

/// Claude Code 2.1.330 answers an interrupt during a running Bash call with
/// the receipt, then the killed call's result (an error), its interrupt
/// marker, an `error_during_execution` result and the prompt's `cancelled`.
#[test]
fn a_stop_during_a_command_cancels_the_turn_and_the_session_takes_the_next_prompt() {
    let mut runtime = ready();
    let user = prompt(
        &mut runtime,
        "Ping for a while",
        "turn-00000000-0000-4000-8000-000000000001",
    );
    assert!(
        user["uuid"].is_string(),
        "the prompt carries its lifecycle id"
    );
    let mut events = Vec::new();
    for sdk in [
        lifecycle(&user, "queued"),
        lifecycle(&user, "started"),
        bash("toolu_1", "ping -n 40 127.0.0.1"),
    ] {
        events.extend(feed(&mut runtime, sdk));
    }
    let interrupt = written(&mut runtime, AdapterCommand::Cancel);
    assert_eq!(interrupt["request"], json!({"subtype":"interrupt"}));
    events.extend(reply(&mut runtime, &interrupt, json!({"still_queued":[]})));
    for sdk in [
        tool_result(
            "toolu_1",
            "The user doesn't want to proceed with this tool use. Correction to the text above: this call was stopped while running, not refused before it ran.",
            json!("User rejected tool use"),
            json!([{"id":"toolu_1","non_execution_kind":"user-rejected"}]),
        ),
        json!({"type":"user","parent_tool_use_id":null,"session_id":"s","message":{"role":"user",
            "content":[{"type":"text","text":"[Request interrupted by user for tool use]"}]}}),
        json!({"type":"result","subtype":"error_during_execution","is_error":true,"stop_reason":"tool_use",
            "terminal_reason":"aborted_tools","errors":["[ede_diagnostic] result_type=user"],"usage":{}}),
        lifecycle(&user, "cancelled"),
        json!({"type":"system","subtype":"task_summary","detail":null,"session_id":"s"}),
    ] {
        events.extend(feed(&mut runtime, sdk));
    }
    // The killed command is left to the cancelled turn, never failed.
    assert_eq!(settled_tools(&events), []);
    assert_eq!(turn_end(&events), Some(TurnState::Cancelled));

    let next = prompt(
        &mut runtime,
        "Reply with hi",
        "turn-00000000-0000-4000-8000-000000000002",
    );
    assert_eq!(next["type"], "user");
    let mut events = Vec::new();
    for sdk in [
        lifecycle(&next, "queued"),
        lifecycle(&next, "started"),
        json!({"type":"assistant","parent_tool_use_id":null,"session_id":"s","message":{"id":"msg_2",
            "content":[{"type":"text","text":"hi"}]}}),
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn","result":"hi","usage":{}}),
        lifecycle(&next, "completed"),
    ] {
        events.extend(feed(&mut runtime, sdk));
    }
    assert_eq!(turn_end(&events), Some(TurnState::Completed));
}

#[test]
fn a_command_that_finished_before_the_stop_keeps_its_outcome() {
    let mut runtime = ready();
    let user = prompt(
        &mut runtime,
        "Two commands",
        "turn-00000000-0000-4000-8000-000000000001",
    );
    let mut events = Vec::new();
    for sdk in [
        lifecycle(&user, "started"),
        bash("toolu_1", "node fail.js"),
        tool_result(
            "toolu_1",
            "Exit code 1\nno",
            json!("Error: Exit code 1\nno"),
            json!([]),
        ),
        bash("toolu_2", "ping -n 40 127.0.0.1"),
    ] {
        events.extend(feed(&mut runtime, sdk));
    }
    let interrupt = written(&mut runtime, AdapterCommand::Cancel);
    events.extend(reply(&mut runtime, &interrupt, json!({"still_queued":[]})));
    for sdk in [
        json!({"type":"result","subtype":"error_during_execution","is_error":true,"usage":{}}),
        lifecycle(&user, "cancelled"),
    ] {
        events.extend(feed(&mut runtime, sdk));
    }
    // The second command, never answered, is not failed by the turn's end.
    assert_eq!(settled_tools(&events), [(ToolState::Failed, Some(1))]);
    assert_eq!(turn_end(&events), Some(TurnState::Cancelled));
}
