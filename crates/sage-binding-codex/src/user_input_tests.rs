use serde_json::{Value, json};

use sage_acp_protocol::{
    intent::{NormalizedPayload, PermissionOptionKind, user_input::UserInputRequest},
    permissions::PermissionDecision,
};

use super::state::CodexAdapter;
use super::tests::{
    answered_at_once, answers, asked, decide, live, server_request, withdrawn_by_codex,
};

const ASK: &str = "item/tool/requestUserInput";

fn ask_timed(adapter: &mut CodexAdapter, timing: &Value) -> UserInputRequest {
    let mut frame = server_request(
        json!(71),
        ASK,
        json!({"itemId": "call-71", "questions": [
            {"id": "scope", "header": "Scope", "question": "Which files?", "isOther": false,
             "isSecret": false, "options": [
                {"label": "All", "description": "Every file"},
                {"label": "Changed", "description": "Only changed files"}]},
            {"id": "branch", "header": "Branch", "question": "Which branch?", "isOther": true,
             "isSecret": false, "options": [{"label": "main", "description": "Default"}]},
            {"id": "token", "header": "Token", "question": "API token?", "isOther": false,
             "isSecret": true, "options": []}
        ]}),
    );
    let params = frame["params"].as_object_mut().unwrap();
    params.extend(timing.as_object().unwrap().clone());
    let NormalizedPayload::PermissionRequest {
        offered_option_kinds: Some(kinds),
        user_input: Some(request),
        ..
    } = asked(adapter, &frame)
    else {
        panic!("the request must carry its questions");
    };
    assert_eq!(kinds.as_slice(), [PermissionOptionKind::RejectOnce]);
    *request
}

fn ask(adapter: &mut CodexAdapter) -> UserInputRequest {
    ask_timed(adapter, &json!({}))
}

#[test]
fn a_question_card_shows_its_questions_and_is_answered_once_but_never_allowed() {
    let mut adapter = live();
    let request = ask(&mut adapter);
    let [_, branch, token] = request.questions.as_slice() else {
        panic!("three questions, got {request:?}");
    };
    assert!(branch.allows_other);
    assert!(token.secret && token.options.is_none());
    for wrong in [
        PermissionDecision::AllowOnce,
        PermissionDecision::ALLOW_ALWAYS,
    ] {
        assert!(
            adapter
                .resolve_pending_permission("number:71", &wrong)
                .is_err(),
            "{wrong:?}"
        );
    }
    let filled = answers(json!([
        {"questionId": "scope", "selectedOption": "Changed"},
        {"questionId": "branch", "text": " release/1.2 "},
        {"questionId": "token", "text": "s3cret-token"}
    ]));
    assert_eq!(
        decide(&mut adapter, "number:71", &filled),
        json!({"id": 71, "result": {"answers": {
            "scope": {"answers": ["Changed"]},
            "branch": {"answers": ["user_note: release/1.2"]},
            "token": {"answers": ["user_note: s3cret-token"]}
        }}})
    );
    assert!(
        adapter
            .resolve_pending_permission("number:71", &filled)
            .is_err()
    );
    assert!(adapter.cancelled_permission_response("number:71").is_err());
}

#[test]
fn a_request_keeps_waiting_unless_codex_names_a_window() {
    for (timing, window) in [
        (json!({"isBlocking": false, "autoResolutionMs": null}), None),
        (json!({}), None),
        (
            json!({"isBlocking": false, "autoResolutionMs": 5000}),
            Some(5000),
        ),
    ] {
        let request = ask_timed(&mut live(), &timing);
        assert_eq!(request.auto_resolution_window_ms(), window, "{timing}");
    }
}

#[test]
fn a_question_is_cancelled_declined_or_withdrawn() {
    let empty = json!({"id": 71, "result": {"answers": {}}});
    let mut adapter = live();
    ask(&mut adapter);
    let interrupted = adapter
        .cancelled_permission_response("number:71")
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&interrupted).unwrap(),
        empty
    );
    assert_eq!(
        decide(&mut adapter, "number:71", &PermissionDecision::DENY),
        empty
    );
    let mut adapter = live();
    ask(&mut adapter);
    withdrawn_by_codex(&mut adapter, json!(71));
}

#[test]
fn unanswerable_questions_are_declined_at_once() {
    let question =
        |id: usize| json!({"id": id.to_string(), "header": "", "question": "?", "options": null});
    let too_many: Vec<_> = (0..9).map(question).collect();
    for (id, questions) in [
        ("too many", too_many),
        ("same id twice", vec![question(1), question(1)]),
    ] {
        let frame = server_request(
            json!(id),
            ASK,
            json!({"itemId": "call", "questions": questions}),
        );
        assert_eq!(
            answered_at_once(&mut live(), &frame),
            json!({"id": id, "result": {"answers": {}}})
        );
    }
}
