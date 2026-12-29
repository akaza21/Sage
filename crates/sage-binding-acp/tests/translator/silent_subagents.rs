use serde_json::{Value, json};

use sage_acp_core::NoResources;
use sage_acp_protocol::intent::NormalizedPayload;
use sage_binding_acp::{StandardAcpEvent, StandardAcpTranslator};

use super::antigravity_turn;

fn update(translator: &mut StandardAcpTranslator, update: Value) -> Vec<StandardAcpEvent> {
    let frame = json!({"method": "session/update",
        "params": {"sessionId": "session-1", "update": update}});
    translator
        .translate_notification_value(frame, &NoResources)
        .unwrap()
}

fn launch(translator: &mut StandardAcpTranslator, call: &str) -> Vec<StandardAcpEvent> {
    let input = json!({"Prompt": "Run a command.", "Role": "Runner", "TypeName": "self"});
    let sent = |kind, status| {
        json!({"sessionUpdate": kind, "toolCallId": call, "name": "invoke_subagent",
            "title": "Run invoke_subagent", "kind": "other", "status": status, "rawInput": input})
    };
    update(translator, sent("tool_call", "in_progress"));
    update(translator, sent("tool_call_update", "completed"))
}

fn work(translator: &mut StandardAcpTranslator, call: &str, status: &str) -> Vec<StandardAcpEvent> {
    let kind = match status {
        "pending" => "tool_call",
        _ => "tool_call_update",
    };
    let step = json!({"sessionUpdate": kind, "toolCallId": call, "name": "run_command",
        "title": "sleep 25", "kind": "execute", "status": status,
        "rawInput": {"CommandLine": "sleep 25"}});
    update(translator, step)
}

fn states(events: &[StandardAcpEvent]) -> Vec<(&str, &str)> {
    let states = events.iter().filter_map(|event| match event {
        StandardAcpEvent::ChildThreadItem {
            external_key,
            payload: NormalizedPayload::Collaboration { agent_states, .. },
            ..
        } => Some((external_key.as_str(), agent_states.as_slice()[0].1.as_str())),
        _ => None,
    });
    states.collect()
}

fn tabs_with_a_step(events: &[StandardAcpEvent]) -> Vec<&str> {
    let tabs = events.iter().filter_map(|event| match event {
        StandardAcpEvent::ChildLiveItem {
            child_thread_id, ..
        } => Some(child_thread_id.as_str()),
        _ => None,
    });
    tabs.collect()
}

fn end_turn(translator: &mut StandardAcpTranslator) -> Vec<StandardAcpEvent> {
    let ended = json!({"id": "prompt-1", "result": {"stopReason": "end_turn"}});
    translator.translate_prompt_result_value(ended).unwrap()
}

#[test]
fn an_antigravity_subagent_works_until_the_turn_ends_and_its_tab_shows_its_steps() {
    let mut turn = antigravity_turn();
    assert_eq!(
        states(&launch(&mut turn, "call_1")),
        [("call_1", "running")]
    );
    for status in ["pending", "in_progress", "completed"] {
        let events = work(&mut turn, "child-a:call_2", status);
        assert_eq!(tabs_with_a_step(&events), ["call_1"], "{status}");
    }
    assert_eq!(states(&end_turn(&mut turn)), [("call_1", "completed")]);
}

#[test]
fn steps_that_could_be_of_two_antigravity_subagents_are_given_to_neither() {
    let mut turn = antigravity_turn();
    launch(&mut turn, "call_1");
    launch(&mut turn, "call_2");
    let events = work(&mut turn, "child-a:call_3", "pending");
    assert!(tabs_with_a_step(&events).is_empty());
    let still_working = [("call_1", "interrupted"), ("call_2", "interrupted")];
    assert_eq!(states(&end_turn(&mut turn)), still_working);
}

#[test]
fn antigravity_shows_the_last_word_before_it_waits() {
    let mut turn = antigravity_turn();
    let said = json!({"sessionUpdate": "agent_message_chunk", "messageId": "step-3",
        "content": {"type": "text", "text": "Waiting for its report."}});
    update(&mut turn, said);
    let step_ended = json!({"sessionUpdate": "usage_update", "used": 12931,
        "_meta": {"antigravity": {"turnUsage": {"totalTokens": 25559}}}});
    let shown = update(&mut turn, step_ended).into_iter().any(|event| {
        matches!(event, StandardAcpEvent::Item { payload: NormalizedPayload::Text { text, .. }, .. }
            if text.as_str() == "Waiting for its report.")
    });
    assert!(shown);
}
