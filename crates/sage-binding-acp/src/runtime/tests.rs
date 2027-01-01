use serde_json::{Value, json};

use sage_acp_core::{
    AdapterBatch, AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError, HarnessAdapter,
    StructuralError,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode, contract::SageServerRequestId, intent::NormalizedPayload,
    lifecycle::TurnState, permissions::PermissionDecision,
};

use crate::test_support::*;

mod agy_access;
mod pr6_resilience;

fn start_turn(fixture: &mut Fixture) -> u64 {
    let request = fixture
        .runtime
        .command(sage_acp_core::test_support::prompt_command(
            "Hello agent",
            "message-1",
            SessionAccessMode::Ask,
        ))
        .expect("prompt");
    let value = written(&mut fixture.runtime, request);
    assert_eq!(value["method"], "session/prompt");
    value["id"].as_u64().unwrap()
}

fn elicit(fixture: &mut Fixture, params: Value) -> (SageServerRequestId, NormalizedPayload) {
    let batch = ingest(
        &mut fixture.runtime,
        json!({"jsonrpc": "2.0", "id": 90, "method": "elicitation/create", "params": params}),
    );
    let [
        AdapterEvent::PermissionRequest {
            external_request_id,
            payload,
            ..
        },
    ] = batch.events()
    else {
        panic!("one question card, got {:?}", batch.events());
    };
    assert!(batch.egress().is_empty(), "the agent waits for the user");
    (
        SageServerRequestId::parse(external_request_id.as_str()).unwrap(),
        payload.clone(),
    )
}

fn answer(
    fixture: &mut Fixture,
    request_id: SageServerRequestId,
    decision: PermissionDecision,
) -> Result<AdapterEgress, AdapterRuntimeError> {
    fixture.runtime.command(AdapterCommand::ResolvePermission {
        request_id,
        decision,
    })
}

fn form_params() -> Value {
    json!({"sessionId": SESSION, "mode": "form", "message": "Which branch?",
        "requestedSchema": {"type": "object", "properties": {
            "branch": {"type": "string", "title": "Branch",
                "oneOf": [{"const": "main", "title": "main"}, {"const": "dev", "title": "dev"}]}
        }, "required": ["branch"]}})
}

fn auth_required() -> Value {
    json!({"jsonrpc": "2.0", "id": 2,
        "error": {"code": -32000, "message": "Authentication required"}})
}

fn tool_call(id: &str, kind: &str, status: &str) -> Value {
    json!({"sessionUpdate": "tool_call", "toolCallId": id, "title": "Run tool",
        "kind": kind, "status": status})
}

fn assert_refused_reply(batch: &AdapterBatch, id: u64) {
    assert_eq!(batch.egress().len(), 1);
    assert!(batch.egress()[0].token().is_reply());
    let reply = wire(&batch.egress()[0]);
    assert_eq!(reply["id"], id);
    assert_eq!(reply["error"]["code"], -32000);
}

#[test]
fn initialize_advertises_what_sage_implements_and_reads_the_agent() {
    let mut fixture = custom_runtime("initialize");
    let request = initialize(
        &mut fixture,
        json!({"promptCapabilities": {"embeddedContext": true}, "sessionCapabilities": {"close": {}}}),
        json!([]),
    );
    assert_eq!(
        request["params"]["clientCapabilities"],
        json!({
            "fs": {"readTextFile": false, "writeTextFile": true},
            "auth": {"terminal": true},
            "session": {"cursors": {}},
            "terminal": false,
            "elicitation": {"form": {}, "url": {}}
        })
    );
    let capabilities = fixture.runtime.capabilities().expect("capabilities");
    assert!(capabilities.prompt_resources);
    assert!(capabilities.close_session);

    let mut silent = custom_runtime("initialize-silent");
    initialize(&mut silent, json!({}), json!([]));
    let capabilities = silent.runtime.capabilities().expect("capabilities");
    assert!(!capabilities.prompt_resources);
    assert!(
        !capabilities.close_session,
        "an agent that does not advertise close is never sent session/close"
    );
}

#[test]
fn a_plain_turn_runs_without_any_mode_switch() {
    let mut fixture = running("plain");
    let prompt = start_turn(&mut fixture);
    let batch = session_update(
        &mut fixture.runtime,
        json!({"sessionUpdate": "agent_message_chunk",
            "content": {"type": "text", "text": "Hi there"}}),
    );
    assert!(
        batch
            .events()
            .iter()
            .any(|event| matches!(event, AdapterEvent::Item { .. }))
    );
    let batch = ingest(
        &mut fixture.runtime,
        json!({"jsonrpc": "2.0", "id": prompt, "result": {"stopReason": "end_turn"}}),
    );
    let AdapterEvent::Turn { id, state } = batch.events().last().expect("turn") else {
        panic!("terminal turn event");
    };
    assert_eq!(*state, TurnState::Completed);
    assert_eq!(
        id.turn_id.as_ref().unwrap().as_str(),
        format!("custom-acp-slot-1-prompt-{prompt}")
    );
}

#[test]
fn a_form_elicitation_is_answered_with_the_typed_content() {
    let mut fixture = running("form");
    start_turn(&mut fixture);
    let (request, payload) = elicit(&mut fixture, form_params());
    let NormalizedPayload::PermissionRequest { user_input, .. } = payload else {
        panic!("question payload");
    };
    assert_eq!(user_input.expect("form").questions.as_slice().len(), 1);
    let answers =
        serde_json::from_value(json!([{"questionId": "branch", "selectedOption": "dev"}])).unwrap();
    let reply = answer(
        &mut fixture,
        request.clone(),
        PermissionDecision::Answer(answers),
    )
    .expect("answer");
    assert!(reply.token().allow_request().is_some());
    assert_eq!(
        written(&mut fixture.runtime, reply),
        json!({"jsonrpc": "2.0", "id": 90, "result": {"action": "accept", "content": {"branch": "dev"}}})
    );
    assert!(
        answer(&mut fixture, request, PermissionDecision::DENY).is_err(),
        "an answered question cannot be answered again"
    );
}

#[test]
fn a_url_elicitation_is_accepted_without_content_and_a_deny_declines() {
    let mut fixture = running("url");
    start_turn(&mut fixture);
    let (request, _) = elicit(
        &mut fixture,
        json!({"sessionId": SESSION, "mode": "url", "elicitationId": "e1",
            "message": "Sign in to the docs server", "url": "https://auth.example.com/authorize"}),
    );
    let none = serde_json::from_value(json!([])).unwrap();
    let reply = answer(&mut fixture, request, PermissionDecision::Answer(none)).expect("answer");
    assert_eq!(
        written(&mut fixture.runtime, reply)["result"],
        json!({"action": "accept"})
    );

    let mut declined = running("decline");
    start_turn(&mut declined);
    let (request, _) = elicit(&mut declined, form_params());
    let reply = answer(&mut declined, request, PermissionDecision::DENY).expect("answer");
    assert!(reply.token().deny_request().is_some());
    declined
        .runtime
        .commit_mandatory_egress(reply.token())
        .expect("commit decline");
    assert_eq!(
        written(&mut declined.runtime, reply)["result"],
        json!({"action": "decline"})
    );
}

#[test]
fn a_cancelled_turn_cancels_its_pending_elicitation() {
    let mut fixture = running("cancel");
    start_turn(&mut fixture);
    let (request, _) = elicit(&mut fixture, form_params());
    let reply = fixture
        .runtime
        .cancel_permission(&request)
        .expect("cancel reply")
        .expect("a reply frame");
    assert!(reply.token().cancelled_permission_request().is_some());
    fixture
        .runtime
        .commit_mandatory_egress(reply.token())
        .expect("commit cancel");
    assert_eq!(
        written(&mut fixture.runtime, reply)["result"],
        json!({"action": "cancel"})
    );
}

#[test]
fn an_elicitation_outside_a_turn_or_for_another_session_is_cancelled_at_once() {
    let mut fixture = running("idle");
    let mut foreign = form_params();
    foreign["sessionId"] = json!("another-session");
    for (case, params) in [("idle", form_params()), ("foreign", foreign)] {
        let batch = ingest(
            &mut fixture.runtime,
            json!({"jsonrpc": "2.0", "id": 91, "method": "elicitation/create", "params": params}),
        );
        assert!(batch.events().is_empty(), "{case}");
        let reply = wire(&batch.egress()[0]);
        assert_eq!(reply["result"], json!({"action": "cancel"}), "{case}");
        if case == "idle" {
            start_turn(&mut fixture);
        }
    }
}

#[test]
fn sign_in_without_input_authenticates_and_opens_the_session_again() {
    let mut fixture = custom_runtime("auth");
    initialize(
        &mut fixture,
        json!({}),
        json!([{"id": "browser", "name": "Browser sign-in"}]),
    );
    open_session(&mut fixture);
    let batch = ingest(&mut fixture.runtime, auth_required());
    let Ok([authenticate]) = <[AdapterEgress; 1]>::try_from(batch.into_parts().1) else {
        panic!("one authenticate request");
    };
    assert_eq!(
        written(&mut fixture.runtime, authenticate),
        json!({"jsonrpc": "2.0", "id": 3, "method": "authenticate", "params": {"methodId": "browser"}})
    );
    let batch = ingest(
        &mut fixture.runtime,
        json!({"jsonrpc": "2.0", "id": 3, "result": {}}),
    );
    let Ok([reopen]) = <[AdapterEgress; 1]>::try_from(batch.into_parts().1) else {
        panic!("session/new again");
    };
    let reopen = written(&mut fixture.runtime, reopen);
    assert_eq!(reopen["method"], "session/new");
    assert_eq!(reopen["id"], 4);
    ready(&mut fixture, 4);
}

#[test]
fn multiple_agent_auth_methods_refuse_without_guessing_and_record_offered_methods() {
    let mut fixture = custom_runtime("auth-multi");
    initialize(
        &mut fixture,
        json!({}),
        json!([
            {"id": "oauth-personal", "name": "Google Account", "description": "Personal account"},
            {"id": "oauth-business", "name": "Gemini Enterprise", "description": "Workspace account"},
            {"id": "terminal-login", "name": "Terminal Login", "type": "terminal", "args": ["--login"]}
        ]),
    );
    open_session(&mut fixture);
    let refused = fixture.runtime.ingest(&frame(auth_required()), &Mapper);
    assert!(matches!(refused, Err(AdapterRuntimeError::SignInRequired)));
    let detail = fixture.runtime.refusal_detail().expect("refusal detail");
    assert_eq!(detail.offered_auth_methods().len(), 3);
    assert_eq!(detail.offered_auth_methods()[0].id, "oauth-personal");
    assert_eq!(
        detail.offered_auth_methods()[0].description.as_deref(),
        Some("Personal account")
    );
    assert_eq!(fixture.registration.offered_auth_methods().len(), 3);
    assert_eq!(
        fixture.registration.offered_auth_methods()[2].terminal_args,
        ["--login"]
    );
}

#[test]
fn dense_acp_tool_update_recovers_while_dense_permission_request_fails_closed() {
    let mut fixture = running("dense-tool");
    start_turn(&mut fixture);
    session_update(
        &mut fixture.runtime,
        tool_call("tool-1", "read", "in_progress"),
    );

    let mut dense = tool_call("tool-1", "read", "completed");
    dense["sessionUpdate"] = json!("tool_call_update");
    dense["rawOutput"] = json!({"tree": vec![json!({"path": "f.rs"}); 700]});
    let dense = frame(json!({"jsonrpc": "2.0", "method": "session/update",
        "params": {"sessionId": SESSION, "update": dense}}));
    assert_eq!(
        fixture.runtime.validate_ingress(&dense),
        Err(StructuralError::ArrayTooLarge)
    );
    let recovered = fixture
        .runtime
        .recover_structural_frame(&dense, StructuralError::ArrayTooLarge, &Mapper)
        .expect("dense ACP tool update recovers cleanly");
    assert!(matches!(recovered.events(), [AdapterEvent::Item { .. }]));

    let dense_perm = frame(json!({
        "jsonrpc": "2.0", "id": 99, "method": "session/request_permission",
        "params": {"sessionId": SESSION,
            "options": vec![json!({"optionId": "allow", "kind": "allow_once"}); 700]}
    }));
    let refused = fixture
        .runtime
        .recover_structural_frame(&dense_perm, StructuralError::ArrayTooLarge, &Mapper)
        .expect("unadmittable dense permission refuses cleanly instead of tearing down");
    assert_refused_reply(&refused, 99);
}
