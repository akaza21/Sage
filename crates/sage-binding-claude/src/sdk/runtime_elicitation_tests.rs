use super::*;
use sage_acp_protocol::{intent::user_input::UserInputAnswers, lifecycle::ToolState};

fn row_state(events: &[AdapterEvent]) -> Option<ToolState> {
    events.iter().rev().find_map(|event| match event {
        AdapterEvent::Item { tool_state, .. } => *tool_state,
        _ => None,
    })
}

fn answer(
    runtime: &mut ClaudeSdkRuntime,
    request_id: &str,
    decision: PermissionDecision,
) -> (Value, Vec<AdapterEvent>) {
    let egress = resolve(runtime, request_id, decision);
    let sdk = answered(runtime, egress);
    let delivered = runtime
        .answers_delivered(&Mapper)
        .unwrap()
        .map(|batch| batch.into_parts().0)
        .unwrap_or_default();
    (sdk["response"].clone(), delivered)
}

#[test]
fn a_tool_runs_as_claude_code_sends_it_and_again_once_its_approval_is_delivered() {
    let mut runtime = prompted();
    let input = json!({"command":"sleep 30"});
    let sent = feed(&mut runtime, tool_use("m", "t1", "Bash", input.clone()));
    assert_eq!(row_state(&sent), Some(ToolState::InProgress));
    let request = can_use_tool("cli-1", "Bash", "t1", input.clone());
    let request_id = card(&feed(&mut runtime, request), "approval card");
    let (reply, delivered) = answer(&mut runtime, &request_id, PermissionDecision::AllowOnce);
    assert_eq!(
        reply,
        json!({"subtype":"success","request_id":"cli-1",
            "response":{"behavior":"allow","updatedInput":input}})
    );
    assert_eq!(row_state(&delivered), Some(ToolState::InProgress));
    let done = feed(&mut runtime, tool_result("t1", false));
    assert_eq!(row_state(&done), Some(ToolState::Completed));
}

#[test]
fn an_approval_that_opened_its_row_runs_it_once_allowed_and_a_late_delivery_leaves_it_finished() {
    let mut runtime = prompted();
    let request = can_use_tool("cli-1", "Bash", "t1", json!({"command":"ls"}));
    let request_id = card(&feed(&mut runtime, request), "approval card");
    let token = resolve(&mut runtime, &request_id, PermissionDecision::AllowOnce).into_token();
    runtime
        .resolve_egress(token.clone(), EgressResolution::Queued)
        .unwrap();
    let done = feed(&mut runtime, tool_result("t1", false));
    assert_eq!(row_state(&done), Some(ToolState::Completed));
    runtime
        .resolve_egress(token, EgressResolution::Written)
        .unwrap();
    assert!(runtime.answers_delivered(&Mapper).unwrap().is_none());
}

fn elicit(runtime: &mut ClaudeSdkRuntime, request: Value) -> (Vec<AdapterEvent>, Vec<Value>) {
    let request = json!({"type":"control_request","request_id":"el-1","request":request});
    let (events, egress) = ingest(runtime, request);
    (events, egress.iter().map(body).collect())
}

fn token_form() -> Value {
    json!({"subtype":"elicitation","mcp_server_name":"tickets","message":"Which project?",
        "mode":"form","elicitation_id":"e1","requested_schema":{"type":"object",
        "properties":{"project":{"type":"string","title":"Project","enum":["web","api"]},
            "count":{"type":"integer","title":"How many","minimum":1,"maximum":5}},
        "required":["project"]}})
}

#[test]
fn an_mcp_form_becomes_a_question_card_and_its_answers_return_as_typed_content() {
    let mut runtime = prompted();
    let (events, replies) = elicit(&mut runtime, token_form());
    assert!(replies.is_empty(), "Claude Code waits for the user");
    let (request_id, payload) = card_with_payload(&events).expect("question card");
    let NormalizedPayload::PermissionRequest {
        user_input: Some(form),
        reason: Some(asks),
        ..
    } = payload
    else {
        panic!("the card asks the form: {payload:?}");
    };
    assert_eq!(asks.as_str(), "tickets: Which project?");
    let ids: Vec<_> = form
        .questions
        .as_slice()
        .iter()
        .map(|question| question.id.as_str())
        .collect();
    assert_eq!(ids, ["project", "count"]);
    let answers: UserInputAnswers = serde_json::from_value(json!([
        {"questionId":"project","selectedOption":"api"},{"questionId":"count","text":"3"}]))
    .unwrap();
    let (reply, delivered) = answer(
        &mut runtime,
        &request_id,
        PermissionDecision::Answer(answers),
    );
    assert_eq!(
        reply,
        json!({"subtype":"success","request_id":"el-1",
            "response":{"action":"accept","content":{"project":"api","count":3}}})
    );
    assert_eq!(row_state(&delivered), Some(ToolState::Completed));
    assert!(completed(&feed(&mut runtime, finished())));
}

#[test]
fn a_declined_form_and_an_opened_link_are_told_to_the_mcp_server() {
    let link = json!({"subtype":"elicitation","mcp_server_name":"docs","message":"Sign in",
        "mode":"url","url":"https://auth.example.com/start?x=1","elicitation_id":"e2"});
    let opened = PermissionDecision::Answer(serde_json::from_value(json!([])).unwrap());
    for (request, host, decision, action) in [
        (token_form(), None, PermissionDecision::DENY, "decline"),
        (link, Some("auth.example.com"), opened, "accept"),
    ] {
        let mut runtime = prompted();
        let (events, _) = elicit(&mut runtime, request);
        let Some((
            request_id,
            NormalizedPayload::PermissionRequest {
                user_input: Some(form),
                ..
            },
        )) = card_with_payload(&events)
        else {
            panic!("{action}: the card asks: {events:?}");
        };
        assert_eq!(form.url.as_ref().map(|url| url.host.as_str()), host);
        let (reply, _) = answer(&mut runtime, &request_id, decision);
        assert_eq!(reply["response"], json!({"action":action}));
    }
}

#[test]
fn an_elicitation_sage_cannot_show_or_hold_is_answered_at_once() {
    let email = json!({"subtype":"elicitation","mcp_server_name":"x","message":"Email?","mode":"form",
        "requested_schema":{"type":"object","properties":{"email":{"type":"string","format":"email"}}}});
    for (mut runtime, request, action) in [
        (prompted(), email, "decline"),
        (ready(), token_form(), "cancel"),
    ] {
        let (events, replies) = elicit(&mut runtime, request);
        assert!(card_of(&events).is_none(), "{action}");
        assert_eq!(
            replies[0]["response"],
            json!({"subtype":"success","request_id":"el-1","response":{"action":action}})
        );
    }
}

#[test]
fn an_elicitation_still_open_when_the_turn_ends_is_cancelled_for_the_mcp_server() {
    let mut runtime = prompted();
    let (events, _) = elicit(&mut runtime, token_form());
    assert!(card_of(&events).is_some());
    let (_, replies) = ingest(&mut runtime, finished());
    let [reply] = &replies[..] else {
        panic!("the form is answered once");
    };
    assert_eq!(
        body(reply)["response"],
        json!({"subtype":"success","request_id":"el-1","response":{"action":"cancel"}})
    );
}
