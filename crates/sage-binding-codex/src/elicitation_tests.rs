use serde_json::{Value, json};

use sage_acp_protocol::{
    access_mode::SessionAccessMode,
    contract::RequiredText,
    intent::{NormalizedPayload, session_event::SessionScopedEvent, user_input::UserInputKind},
    permissions::PermissionDecision,
    session_control::SessionControl,
};

use super::state::CodexAdapter;
use super::tests::{
    adapter, answered_at_once, answers, asked, decide, events, ingest, live, ready, run_turn,
    server_request, turn_completed, withdrawn_by_codex,
};
use super::{IncomingEvent, IngressDisposition};

fn form() -> Value {
    serde_json::from_slice(include_bytes!(
        "../../../tests/testdata/acp/codex/mcp-elicitation-form.json"
    ))
    .unwrap()
}

fn link() -> Value {
    serde_json::from_slice(include_bytes!(
        "../../../tests/testdata/acp/codex/mcp-elicitation-url.json"
    ))
    .unwrap()
}

#[test]
fn a_form_elicitation_is_asked_on_the_question_card_and_accepted_with_typed_content() {
    let mut adapter = live();
    let NormalizedPayload::PermissionRequest {
        reason: Some(reason),
        user_input: Some(request),
        ..
    } = asked(&mut adapter, &form())
    else {
        panic!("the form must be shown as questions");
    };
    assert_eq!(
        reason.as_str(),
        "tickets: Fill in the ticket before it is filed."
    );
    let questions = request.questions.as_slice();
    let ids: Vec<_> = questions.iter().map(|q| q.id.as_str()).collect();
    assert_eq!(ids, ["title", "priority", "notify", "estimate"]);
    assert_eq!(questions[0].limits.max_length, Some(80));
    assert!(!questions[1].optional && questions[2].optional);
    assert_eq!(questions[3].kind, UserInputKind::Integer);

    let filled = answers(json!([
        {"questionId": "title", "text": "Login fails"},
        {"questionId": "priority", "selectedOption": "Urgent"},
        {"questionId": "notify", "selectedOption": "Yes"},
        {"questionId": "estimate", "text": "8"}
    ]));
    assert_eq!(
        decide(&mut adapter, "number:31", &filled),
        json!({"id": 31, "result": {"action": "accept", "content": {
            "title": "Login fails", "priority": "p1", "notify": true, "estimate": 8
        }}})
    );
}

#[test]
fn a_url_elicitation_is_a_link_request_that_an_approval_cannot_answer() {
    let mut adapter = live();
    let NormalizedPayload::PermissionRequest {
        user_input: Some(request),
        ..
    } = asked(&mut adapter, &link())
    else {
        panic!("the link must be shown on the card");
    };
    assert!(request.questions.as_slice().is_empty());
    let link = request.url.expect("a link request");
    assert_eq!(
        link.url.as_str(),
        "https://tickets.example.com/authorize?state=abc"
    );
    assert_eq!(link.host.as_str(), "tickets.example.com");
    assert!(
        adapter
            .resolve_pending_permission("number:32", &PermissionDecision::AllowOnce)
            .is_err()
    );
    assert_eq!(
        decide(&mut adapter, "number:32", &answers(json!([]))),
        json!({"id": 32, "result": {"action": "accept"}})
    );
}

#[test]
fn a_tool_of_an_mcp_server_is_approved_with_its_values_in_sight() {
    let mut adapter = live();
    let mut frame = form();
    frame["params"]["message"] = json!("Allow the probe MCP server to run tool \"wipe\"?");
    frame["params"]["requestedSchema"] = json!({"type":"object","properties":{}});
    frame["params"]["_meta"] = json!({
        "codex_approval_kind":"mcp_tool_call","tool_params":{"force":true,"path":"/everything"}
    });
    let payload = serde_json::to_value(asked(&mut adapter, &frame)).unwrap();
    assert_eq!(
        payload["payload"]["summary"],
        "Allow the probe MCP server to run tool \"wipe\"?\n\"force\": true\n\"path\": \"/everything\""
    );
    assert_eq!(
        payload["payload"]["offeredOptionKinds"],
        json!(["allow_once", "reject_once"])
    );
    assert_eq!(
        decide(&mut adapter, "number:31", &PermissionDecision::AllowOnce),
        json!({"id": 31, "result": {"action": "accept", "content": {}}})
    );
}

#[test]
fn full_access_runs_mcp_tools_and_asks_only_what_a_server_wants_to_know() {
    let mut adapter = adapter();
    ready(&mut adapter);
    run_turn(&mut adapter, SessionAccessMode::FullAccess);
    let mut tool = form();
    tool["id"] = json!(40);
    tool["params"]["_meta"] = json!({"codex_approval_kind":"mcp_tool_call"});
    assert_eq!(
        answered_at_once(&mut adapter, &tool)["result"],
        json!({"action": "accept", "content": {}})
    );
    let command = server_request(
        json!(41),
        "item/commandExecution/requestApproval",
        json!({"itemId":"item-1","command":"rm -rf data"}),
    );
    assert_eq!(
        answered_at_once(&mut adapter, &command)["result"],
        json!({"decision": "decline"})
    );
    asked(&mut adapter, &form());
}

#[test]
fn elicitations_sage_cannot_show_are_declined_without_ending_the_session() {
    let mut adapter = live();
    let mut pattern = form();
    pattern["params"]["requestedSchema"]["properties"]["title"]["pattern"] = json!("^[A-Z]");
    let mut vendor = form();
    vendor["params"]["mode"] = json!("openai/form");
    let mut credentials = link();
    credentials["params"]["url"] = json!("https://user:secret@tickets.example.com/");
    let mut long_name = form();
    long_name["params"]["serverName"] = json!("s".repeat(513));
    let mut no_name = form();
    no_name["params"]["serverName"] = Value::Null;
    for frame in [pattern, vendor, credentials, long_name, no_name] {
        let reply = answered_at_once(&mut adapter, &frame);
        assert_eq!(reply["result"], json!({"action": "decline"}), "{frame}");
    }
    events(&mut adapter, &turn_completed("turn-1", "completed"));
}

#[test]
fn an_elicitation_without_a_running_turn_is_cancelled() {
    let mut idle = adapter();
    ready(&mut idle);
    let mut untied = link();
    untied["params"]["turnId"] = Value::Null;
    for (case, mut adapter, frame) in [
        ("before the thread is known", adapter(), form()),
        ("between turns", idle, form()),
        ("naming no turn", live(), untied),
    ] {
        let reply = answered_at_once(&mut adapter, &frame);
        assert_eq!(reply["result"], json!({"action": "cancel"}), "{case}");
    }
}

#[test]
fn a_pending_elicitation_is_cancelled_declined_or_withdrawn() {
    let mut adapter = live();
    asked(&mut adapter, &form());
    let cancelled = adapter
        .cancelled_permission_response("number:31")
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&cancelled).unwrap(),
        json!({"id": 31, "result": {"action": "cancel"}})
    );
    assert_eq!(
        decide(&mut adapter, "number:31", &PermissionDecision::DENY),
        json!({"id": 31, "result": {"action": "decline"}})
    );
    let mut adapter = live();
    asked(&mut adapter, &form());
    withdrawn_by_codex(&mut adapter, json!(31));
}

fn startup_failure_notice(adapter: &mut CodexAdapter, failure: Value) -> String {
    let mut frame = json!({"method": "mcpServer/startupStatus/updated", "params": {
        "threadId": "thread-1", "name": "tickets", "status": "failed"
    }});
    let params = frame["params"].as_object_mut().unwrap();
    params.extend(failure.as_object().unwrap().clone());
    let events = events(adapter, &frame);
    let [
        IncomingEvent::Session {
            event: SessionScopedEvent::Notice(notice),
            ..
        },
    ] = events.as_slice()
    else {
        panic!("expected one session notice, got {events:?}");
    };
    assert!(notice.diagnostic, "MCP startup notice must be diagnostic");
    notice.text.as_str().to_owned()
}

#[test]
fn a_failed_mcp_server_becomes_a_notice_with_its_reason_in_safe_text() {
    let mut adapter = live();
    for (failure, notice) in [
        (
            json!({"error": "token expired", "failureReason": "reauthenticationRequired"}),
            "The MCP server tickets needs you to sign in again; its tools are unavailable until then.",
        ),
        (
            json!({"error": "spawn \u{202e}tickets-mcp\u{0007} failed", "failureReason": null}),
            "The MCP server tickets failed to start: spawn tickets-mcp  failed",
        ),
        (
            json!({"failureReason": "quotaExceeded"}),
            "The MCP server tickets failed to start.",
        ),
    ] {
        assert_eq!(startup_failure_notice(&mut adapter, failure), notice);
    }
    events(&mut adapter, &turn_completed("turn-1", "completed"));
}

#[test]
fn a_sign_in_nobody_waits_for_any_more_does_not_block_the_next_mcp_request() {
    let mut adapter = live();
    let name = RequiredText::new("name", "tickets").unwrap();
    let sign_in = SessionControl::SignInMcpServer { name };
    adapter.mcp_request(90, &sign_in).unwrap();
    adapter.abandon_mcp_read();
    adapter
        .mcp_request(91, &SessionControl::ReadMcpServers)
        .unwrap();
    let late = json!({"id": 90, "result": {"authorizationUrl": "https://example.com/sign-in"}});
    assert!(matches!(
        ingest(&mut adapter, &late),
        IngressDisposition::IgnoredLate
    ));
    assert!(adapter.mcp_pending());
}
