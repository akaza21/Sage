use serde_json::{Value, json};

use sage_acp_core::{
    AdapterCommand, AdapterEgress, AdapterEvent, AdapterRuntimeError, EgressResolution,
    HarnessAdapter, NativeRuntime,
};
use sage_acp_protocol::{
    access_mode::SessionAccessMode, contract::SageServerRequestId, intent::NormalizedPayload,
    lifecycle::TurnState, permissions::PermissionDecision,
};

use crate::{StandardAcpBindingSource, test_support::*};

mod antigravity_replay;
mod m2_protocol;
mod m3_protocol;
mod pr6_resilience;
mod protocol_support;
mod session_info;
mod title_read;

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
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 90, "method": "elicitation/create", "params": params})),
            &Mapper,
        )
        .expect("elicitation");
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

fn form_params() -> Value {
    json!({"sessionId": SESSION, "mode": "form", "message": "Which branch?",
        "requestedSchema": {"type": "object", "properties": {
            "branch": {"type": "string", "title": "Branch",
                "oneOf": [{"const": "main", "title": "main"}, {"const": "dev", "title": "dev"}]}
        }, "required": ["branch"]}})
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
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": SESSION,
                "update": {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Hi there"}}}})),
            &Mapper,
        )
        .expect("chunk");
    assert!(
        batch
            .events()
            .iter()
            .any(|event| matches!(event, AdapterEvent::Item { .. }))
    );
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": prompt, "result": {"stopReason": "end_turn"}})),
            &Mapper,
        )
        .expect("terminal");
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
    let reply = fixture
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: request.clone(),
            decision: PermissionDecision::Answer(answers),
        })
        .expect("answer");
    assert!(reply.token().allow_request().is_some());
    assert_eq!(
        written(&mut fixture.runtime, reply),
        json!({"jsonrpc": "2.0", "id": 90, "result": {"action": "accept", "content": {"branch": "dev"}}})
    );
    assert!(
        fixture
            .runtime
            .command(AdapterCommand::ResolvePermission {
                request_id: request,
                decision: PermissionDecision::DENY,
            })
            .is_err(),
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
    let reply = fixture
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: request,
            decision: PermissionDecision::Answer(none),
        })
        .expect("accept");
    assert_eq!(
        written(&mut fixture.runtime, reply)["result"],
        json!({"action": "accept"})
    );

    let mut declined = running("decline");
    start_turn(&mut declined);
    let (request, _) = elicit(&mut declined, form_params());
    let reply = declined
        .runtime
        .command(AdapterCommand::ResolvePermission {
            request_id: request,
            decision: PermissionDecision::DENY,
        })
        .expect("deny");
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
        .expect("cancel reply");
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
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 91, "method": "elicitation/create", "params": form_params()})),
            &Mapper,
        )
        .expect("idle elicitation");
    assert!(batch.events().is_empty());
    assert_eq!(
        wire(&batch.egress()[0])["result"],
        json!({"action": "cancel"})
    );

    start_turn(&mut fixture);
    let mut foreign = form_params();
    foreign["sessionId"] = json!("another-session");
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 92, "method": "elicitation/create", "params": foreign})),
            &Mapper,
        )
        .expect("foreign elicitation");
    assert!(batch.events().is_empty());
    assert_eq!(
        wire(&batch.egress()[0])["result"],
        json!({"action": "cancel"})
    );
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
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -32000, "message": "Authentication required"}})),
            &Mapper,
        )
        .expect("refusal leads to authenticate");
    let Ok([authenticate]) = <[AdapterEgress; 1]>::try_from(batch.into_parts().1) else {
        panic!("one authenticate request");
    };
    assert_eq!(
        written(&mut fixture.runtime, authenticate),
        json!({"jsonrpc": "2.0", "id": 3, "method": "authenticate", "params": {"methodId": "browser"}})
    );
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 3, "result": {}})),
            &Mapper,
        )
        .expect("authenticated");
    let Ok([reopen]) = <[AdapterEgress; 1]>::try_from(batch.into_parts().1) else {
        panic!("session/new again");
    };
    let reopen = written(&mut fixture.runtime, reopen);
    assert_eq!(reopen["method"], "session/new");
    assert_eq!(reopen["id"], 4);
    ready(&mut fixture, 4);
}

#[test]
fn sign_in_that_needs_the_user_is_a_notice_naming_each_method() {
    let mut fixture = custom_runtime("auth-notice");
    initialize(
        &mut fixture,
        json!({}),
        json!([{"id": "term", "name": "Terminal login", "type": "terminal", "args": ["login"]}]),
    );
    open_session(&mut fixture);
    let refused = fixture.runtime.ingest(
        &frame(json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -32000, "message": "Authentication required"}})),
        &Mapper,
    );
    assert!(matches!(refused, Err(AdapterRuntimeError::SignInRequired)));
    let detail = fixture.runtime.refusal_detail().expect("notice");
    assert_eq!(
        detail.message(),
        Some(
            "The agent needs sign-in. It offers: Terminal login (run the agent in a terminal with login)."
        )
    );
}

#[test]
fn an_opened_session_clears_a_sign_in_notice_left_by_an_earlier_refusal() {
    let mut fixture = custom_runtime("auth-cleared");
    fixture
        .registration
        .record_sign_in("Scripted agent needs sign-in. It offers: Terminal login.");
    assert!(fixture.registration.sign_in_notice().is_some());
    initialize(&mut fixture, json!({}), json!([]));
    open_session(&mut fixture);
    ready(&mut fixture, 2);
    assert_eq!(fixture.registration.sign_in_notice(), None);
}

#[test]
fn an_agent_that_refuses_after_authenticating_is_not_told_sage_signs_in() {
    let mut fixture = custom_runtime("auth-again");
    initialize(
        &mut fixture,
        json!({}),
        json!([{"id": "browser", "name": "Browser sign-in"}]),
    );
    open_session(&mut fixture);
    let refusal = json!({"code": -32000, "message": "Authentication required"});
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 2, "error": refusal})),
            &Mapper,
        )
        .expect("authenticate");
    let authenticate = batch.into_parts().1.into_iter().next().expect("egress");
    written(&mut fixture.runtime, authenticate);
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 3, "result": {}})),
            &Mapper,
        )
        .expect("reopen");
    let reopen = batch
        .into_parts()
        .1
        .into_iter()
        .next()
        .expect("session/new");
    written(&mut fixture.runtime, reopen);
    let refused = fixture.runtime.ingest(
        &frame(json!({"jsonrpc": "2.0", "id": 4, "error": refusal})),
        &Mapper,
    );
    assert!(matches!(refused, Err(AdapterRuntimeError::SignInRequired)));
    let expected = "The agent needs sign-in. It offers: Browser sign-in (Sage tried it and the agent did not accept it; sign in outside Sage).";
    assert_eq!(
        fixture.runtime.refusal_detail().expect("notice").message(),
        Some(expected)
    );
    assert_eq!(
        fixture.registration.sign_in_notice().as_deref(),
        Some(expected)
    );
}

#[test]
fn a_failed_authenticate_is_a_sign_in_notice_without_a_second_attempt() {
    let mut fixture = custom_runtime("auth-failed");
    initialize(
        &mut fixture,
        json!({}),
        json!([{"id": "browser", "name": "Browser sign-in"}]),
    );
    open_session(&mut fixture);
    let batch = fixture
        .runtime
        .ingest(
            &frame(json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -32000, "message": "Authentication required"}})),
            &Mapper,
        )
        .expect("authenticate");
    let authenticate = batch.into_parts().1.into_iter().next().expect("egress");
    written(&mut fixture.runtime, authenticate);
    let failed = fixture.runtime.ingest(
        &frame(json!({"jsonrpc": "2.0", "id": 3, "error": {"code": -32603, "message": "browser closed"}})),
        &Mapper,
    );
    assert!(matches!(failed, Err(AdapterRuntimeError::SignInRequired)));
    let notice = fixture.registration.sign_in_notice().expect("notice");
    assert!(!notice.contains("Sage signs in for you"), "{notice}");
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
    let refused = fixture.runtime.ingest(
        &frame(json!({"jsonrpc": "2.0", "id": 2, "error": {"code": -32000, "message": "Authentication required"}})),
        &Mapper,
    );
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
    use sage_acp_core::StructuralError;

    let mut fixture = custom_runtime("dense-tool");
    initialize(&mut fixture, json!({}), json!([]));
    let req = open_session(&mut fixture);
    ready(&mut fixture, req["id"].as_u64().unwrap());
    let _turn = start_turn(&mut fixture);

    let start_tool = frame(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "tool_call",
                "toolCallId": "tool-1",
                "title": "Read file",
                "kind": "read",
                "status": "in_progress"
            }
        }
    }));
    fixture
        .runtime
        .ingest(&start_tool, &Mapper)
        .expect("start tool");

    let dense_tool = frame(json!({
        "jsonrpc": "2.0",
        "method": "session/update",
        "params": {
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "tool-1",
                "title": "Read file",
                "kind": "read",
                "status": "completed",
                "rawOutput": { "tree": vec![json!({"path": "f.rs"}); 700] }
            }
        }
    }));
    assert_eq!(
        fixture.runtime.validate_ingress(&dense_tool),
        Err(StructuralError::ArrayTooLarge)
    );
    let recovered = fixture
        .runtime
        .recover_structural_frame(&dense_tool, StructuralError::ArrayTooLarge, &Mapper)
        .expect("dense ACP tool update recovers cleanly");
    assert!(matches!(recovered.events(), [AdapterEvent::Item { .. }]));

    let dense_perm = frame(json!({
        "jsonrpc": "2.0",
        "id": 99,
        "method": "session/request_permission",
        "params": { "sessionId": SESSION, "options": vec![json!({"optionId":"allow","kind":"allow_once"}); 700] }
    }));
    let refused = fixture
        .runtime
        .recover_structural_frame(&dense_perm, StructuralError::ArrayTooLarge, &Mapper)
        .expect("unadmittable dense permission refuses cleanly instead of tearing down");
    assert_eq!(refused.egress().len(), 1);
    assert!(refused.egress()[0].token().is_reply());
    let wire: Value = serde_json::from_slice(refused.egress()[0].frame().payload()).unwrap();
    assert_eq!(wire["id"], 99);
    assert_eq!(wire["error"]["code"], -32000);
}
