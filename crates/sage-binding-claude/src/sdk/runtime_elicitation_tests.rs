use super::*;
use sage_acp_protocol::{
    intent::user_input::UserInputAnswers, lifecycle::ToolState, permissions::PermissionDecision,
};

fn row_state(events: &[AdapterEvent]) -> Option<ToolState> {
    events.iter().rev().find_map(|event| match event {
        AdapterEvent::Item { tool_state, .. } => *tool_state,
        _ => None,
    })
}

fn card(events: &[AdapterEvent]) -> Option<(String, NormalizedPayload)> {
    events.iter().find_map(|event| match event {
        AdapterEvent::PermissionRequest {
            external_request_id,
            payload,
            ..
        } => Some((external_request_id.as_str().to_owned(), payload.clone())),
        _ => None,
    })
}

fn answer(
    runtime: &mut ClaudeSdkRuntime,
    request_id: &str,
    decision: PermissionDecision,
) -> (Value, Vec<AdapterEvent>) {
    let denied = matches!(decision, PermissionDecision::Deny(_));
    let egress = runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(request_id).unwrap(),
            decision,
        })
        .unwrap();
    let sdk: Value = serde_json::from_slice(egress.frame().payload()).unwrap();
    let token = egress.into_token();
    if denied {
        runtime.commit_mandatory_egress(&token).unwrap();
    }
    for resolution in [EgressResolution::Queued, EgressResolution::Written] {
        runtime.resolve_egress(token.clone(), resolution).unwrap();
    }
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
    let sent = feed(
        &mut runtime,
        json!({"type":"assistant","parent_tool_use_id":null,"message":{"id":"m","content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep 30"}}]}}),
    );
    assert_eq!(row_state(&sent), Some(ToolState::InProgress));
    let asked = feed(
        &mut runtime,
        json!({"type":"control_request","request_id":"cli-1","request":{
            "subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"t1","input":{"command":"sleep 30"}}}),
    );
    let (request_id, _) = card(&asked).expect("approval card");
    let (reply, delivered) = answer(&mut runtime, &request_id, PermissionDecision::AllowOnce);
    assert_eq!(reply["response"]["behavior"], "allow");
    assert_eq!(row_state(&delivered), Some(ToolState::InProgress));
    let done = feed(
        &mut runtime,
        json!({"type":"user","parent_tool_use_id":null,"message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}),
    );
    assert_eq!(row_state(&done), Some(ToolState::Completed));
}

#[test]
fn an_approval_that_opened_its_row_runs_it_once_allowed_and_a_late_delivery_leaves_it_finished() {
    let mut runtime = prompted();
    let asked = feed(
        &mut runtime,
        json!({"type":"control_request","request_id":"cli-1","request":{
            "subtype":"can_use_tool","tool_name":"Bash","tool_use_id":"t1","input":{"command":"ls"}}}),
    );
    let (request_id, _) = card(&asked).expect("approval card");
    let egress = runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: SageServerRequestId::parse(request_id.as_str()).unwrap(),
            decision: PermissionDecision::AllowOnce,
        })
        .unwrap();
    let token = egress.into_token();
    runtime
        .resolve_egress(token.clone(), EgressResolution::Queued)
        .unwrap();
    let done = feed(
        &mut runtime,
        json!({"type":"user","parent_tool_use_id":null,"message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"ok"}]}}),
    );
    assert_eq!(row_state(&done), Some(ToolState::Completed));
    runtime
        .resolve_egress(token, EgressResolution::Written)
        .unwrap();
    assert!(runtime.answers_delivered(&Mapper).unwrap().is_none());
}

fn elicit(runtime: &mut ClaudeSdkRuntime, request: Value) -> (Vec<AdapterEvent>, Vec<Value>) {
    let (events, egress) = runtime
        .ingest(
            &frame(json!({"type":"control_request","request_id":"el-1","request":request})),
            &Mapper,
        )
        .unwrap()
        .into_parts();
    let replies = egress
        .iter()
        .map(|egress| serde_json::from_slice::<Value>(egress.frame().payload()).unwrap())
        .collect();
    (events, replies)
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
    let (request_id, payload) = card(&events).expect("question card");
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
    let ended = feed(
        &mut runtime,
        json!({"type":"result","subtype":"success","is_error":false}),
    );
    assert!(matches!(
        ended.last(),
        Some(AdapterEvent::Turn {
            state: TurnState::Completed,
            ..
        })
    ));
}

#[test]
fn a_declined_elicitation_tells_the_mcp_server_the_user_declined() {
    let mut runtime = prompted();
    let (events, _) = elicit(&mut runtime, token_form());
    let (request_id, _) = card(&events).expect("question card");
    let (reply, _) = answer(&mut runtime, &request_id, PermissionDecision::Deny(None));
    assert_eq!(reply["response"], json!({"action":"decline"}));
}

#[test]
fn a_link_elicitation_is_accepted_without_content_once_the_user_opens_it() {
    let mut runtime = prompted();
    let (events, _) = elicit(
        &mut runtime,
        json!({"subtype":"elicitation","mcp_server_name":"docs","message":"Sign in to continue",
            "mode":"url","url":"https://auth.example.com/start?x=1","elicitation_id":"e2"}),
    );
    let (request_id, payload) = card(&events).expect("link card");
    let NormalizedPayload::PermissionRequest {
        user_input: Some(form),
        ..
    } = payload
    else {
        panic!("the card carries the link: {payload:?}");
    };
    assert_eq!(
        form.url.as_ref().map(|url| url.host.as_str()),
        Some("auth.example.com")
    );
    let none: UserInputAnswers = serde_json::from_value(json!([])).unwrap();
    let (reply, _) = answer(&mut runtime, &request_id, PermissionDecision::Answer(none));
    assert_eq!(reply["response"], json!({"action":"accept"}));
}

#[test]
fn an_elicitation_sage_cannot_show_or_hold_is_answered_at_once() {
    let mut runtime = prompted();
    let (events, replies) = elicit(
        &mut runtime,
        json!({"subtype":"elicitation","mcp_server_name":"x","message":"Email?","mode":"form",
            "requested_schema":{"type":"object","properties":{"email":{"type":"string","format":"email"}}}}),
    );
    assert!(card(&events).is_none());
    assert_eq!(
        replies[0]["response"],
        json!({"subtype":"success","request_id":"el-1","response":{"action":"decline"}})
    );

    let mut idle = ready();
    let (events, replies) = elicit(&mut idle, token_form());
    assert!(card(&events).is_none());
    assert_eq!(
        replies[0]["response"]["response"],
        json!({"action":"cancel"})
    );
}

#[test]
fn an_elicitation_still_open_when_the_turn_ends_is_cancelled_for_the_mcp_server() {
    let mut runtime = prompted();
    let (events, _) = elicit(&mut runtime, token_form());
    assert!(card(&events).is_some());
    let end = json!({"type":"result","subtype":"success","is_error":false});
    let (_, replies) = runtime.ingest(&frame(end), &Mapper).unwrap().into_parts();
    let [reply] = &replies[..] else {
        panic!("the form is answered once");
    };
    let reply: Value = serde_json::from_slice(reply.frame().payload()).unwrap();
    assert_eq!(
        reply["response"],
        json!({"subtype":"success","request_id":"el-1","response":{"action":"cancel"}})
    );
}
