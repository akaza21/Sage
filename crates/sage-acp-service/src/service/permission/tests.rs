pub(crate) mod support;

use std::sync::{Arc, Mutex};

use sage_acp_core::AdapterCommand;
use sage_acp_protocol::{
    contract::{
        RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId,
        SageTurnId,
    },
    permissions::{DenyReason, PermissionDecision},
    scheduler::RuntimeOwner,
};

use super::PermissionDecisionIntent;
use support::{permission_snapshot, service_with_pending_requests};

fn intent(
    owner: &RuntimeOwner,
    request_id: &str,
    decision: PermissionDecision,
) -> PermissionDecisionIntent {
    PermissionDecisionIntent {
        project_id: owner.project_id.clone(),
        chat_id: owner.chat_id.clone(),
        session_id: owner.session_id.clone(),
        turn_id: SageTurnId::parse("turn-permission").unwrap(),
        runtime_epoch: owner.runtime_epoch,
        request_id: SageServerRequestId::parse(request_id).unwrap(),
        decision,
    }
}

#[test]
fn a_refused_decision_leaves_durable_and_runtime_state_untouched() {
    type Forge = fn(&mut PermissionDecisionIntent);
    let commands = Arc::new(Mutex::new(Vec::new()));
    let (service, owner) = service_with_pending_requests(Arc::clone(&commands));
    let deny = || intent(&owner, "scoped-deny", PermissionDecision::DENY);
    let forged: [(&str, Forge); 6] = [
        ("project", |forged| {
            forged.project_id = SageProjectId::parse("forged").unwrap();
        }),
        ("chat", |forged| {
            forged.chat_id = SageChatId::parse("forged").unwrap();
        }),
        ("session", |forged| {
            forged.session_id = SageAgentSessionId::parse("forged").unwrap();
        }),
        ("turn", |forged| {
            forged.turn_id = SageTurnId::parse("forged").unwrap();
        }),
        ("epoch", |forged| forged.runtime_epoch = RuntimeEpoch::ZERO),
        ("the harness's own request id", |forged| {
            forged.request_id = SageServerRequestId::parse("request-deny").unwrap();
        }),
    ];
    let mut cases: Vec<_> = forged
        .into_iter()
        .map(|(case, forge)| {
            let mut intent = deny();
            forge(&mut intent);
            (case, "scoped-deny", intent)
        })
        .collect();
    for (case, request, decision) in [
        (
            "unoffered allow",
            "scoped-deny",
            PermissionDecision::AllowOnce,
        ),
        (
            "unoffered always",
            "request-allow",
            PermissionDecision::ALLOW_ALWAYS,
        ),
        (
            "refused by the agent",
            "request-refused",
            PermissionDecision::DENY,
        ),
        ("refused again", "request-refused", PermissionDecision::DENY),
    ] {
        cases.push((case, request, intent(&owner, request, decision)));
    }
    for (case, request, intent) in cases {
        let before = permission_snapshot(&service, request);
        assert!(
            service.resolve_permission_decision(intent).is_err(),
            "{case}"
        );
        assert_eq!(permission_snapshot(&service, request), before, "{case}");
        assert!(commands.lock().unwrap().is_empty(), "{case}");
    }
    service.resolve_permission_decision(deny()).unwrap();
    assert_eq!(commands.lock().unwrap().len(), 1);
    service.shutdown_blocking().unwrap();
}

#[test]
fn decisions_reach_the_runtime_with_a_refusal_reason_only_where_it_is_accepted() {
    let commands = Arc::new(Mutex::new(Vec::new()));
    let (service, owner) = service_with_pending_requests(Arc::clone(&commands));
    let because = || PermissionDecision::Deny(DenyReason::parse("use the fixture data").unwrap());
    for (request, decision) in [
        ("request-ask", PermissionDecision::Ask),
        ("scoped-deny", because()),
        ("request-allow", PermissionDecision::AllowOnce),
        ("request-ask", because()),
    ] {
        let response = service
            .resolve_permission_decision(intent(&owner, request, decision))
            .unwrap();
        let response = serde_json::to_value(response).unwrap();
        assert_eq!(response["chatId"], owner.chat_id.as_str());
        assert_eq!(response["turnId"], "turn-permission");
        assert_eq!(response["requestId"], request);
    }
    let decisions: Vec<_> = commands
        .lock()
        .unwrap()
        .drain(..)
        .map(|command| match command {
            AdapterCommand::ResolvePermission {
                request_id,
                decision,
            } => (request_id.as_str().to_owned(), decision),
            _ => panic!("permission routing must use AdapterCommand::ResolvePermission"),
        })
        .collect();
    assert_eq!(
        decisions,
        [
            ("scoped-deny".to_owned(), PermissionDecision::DENY),
            ("request-allow".to_owned(), PermissionDecision::AllowOnce),
            ("request-ask".to_owned(), because()),
        ]
    );
    service.shutdown_blocking().unwrap();
}

#[test]
fn only_matching_answers_resolve_a_question_and_approvals_never_take_answers() {
    use sage_acp_protocol::{
        contract::{BoundedVec, SafeText},
        intent::{NormalizedPayload, PermissionOptionKind, ToolCategory},
    };
    use serde_json::json;

    let request =
        |offered: Vec<PermissionOptionKind>, user_input| NormalizedPayload::PermissionRequest {
            category: ToolCategory::Other,
            summary: SafeText::new("summary", "request").unwrap(),
            always_allow_scopes: Default::default(),
            accepts_deny_reason: false,
            offered_option_kinds: Some(BoundedVec::new("offered", offered).unwrap()),
            reason: None,
            user_input,
            is_plan_approval: false,
        };
    let approval = request(
        vec![
            PermissionOptionKind::AllowOnce,
            PermissionOptionKind::RejectOnce,
        ],
        None,
    );
    let question = request(
        vec![PermissionOptionKind::RejectOnce],
        Some(Box::new(
            serde_json::from_value(json!({"questions": [{
                "id": "q", "header": "", "question": "?",
                "options": [{"label": "A", "description": ""}]
            }]}))
            .unwrap(),
        )),
    );
    let answer = |value| PermissionDecision::Answer(serde_json::from_value(value).unwrap());
    let matching = answer(json!([{"questionId": "q", "selectedOption": "A"}]));
    let unoffered = answer(json!([{"questionId": "q", "selectedOption": "B"}]));

    assert!(super::admits(&PermissionDecision::AllowOnce, &approval));
    assert!(!super::admits(&PermissionDecision::ALLOW_ALWAYS, &approval));
    assert!(!super::admits(&matching, &approval));
    assert!(super::admits(&matching, &question));
    assert!(!super::admits(&unoffered, &question));
    assert!(!super::admits(&PermissionDecision::AllowOnce, &question));
    assert!(super::admits(&PermissionDecision::DENY, &question));
    let confirmation = request(
        vec![PermissionOptionKind::AllowOnce, PermissionOptionKind::AllowAlways, PermissionOptionKind::RejectOnce],
        Some(Box::new(serde_json::from_value(json!({"questions":[{
            "id":"confirm", "header":"Continue?", "question":"Apply this change?", "kind":"confirm"
        }]})).unwrap())),
    );
    assert!(super::admits(&PermissionDecision::AllowOnce, &confirmation));
    assert!(!super::admits(
        &PermissionDecision::ALLOW_ALWAYS,
        &confirmation
    ));
    assert!(!super::admits(&matching, &confirmation));
    assert!(super::admits(&PermissionDecision::DENY, &confirmation));
}

#[test]
fn an_answer_keeps_only_its_non_secret_fields_with_the_request() {
    let commands = Arc::new(Mutex::new(Vec::new()));
    let (service, owner) = service_with_pending_requests(Arc::clone(&commands));
    service
        .resolve_permission_decision(intent(
            &owner,
            "request-question",
            PermissionDecision::Answer(
                serde_json::from_value(serde_json::json!([
                    {"questionId": "framework", "selectedOption": "Vitest"},
                    {"questionId": "token", "text": "s3cret-value"}
                ]))
                .unwrap(),
            ),
        ))
        .unwrap();
    let connection = service.database.connection();
    let stored: Vec<String> = connection
        .prepare("SELECT payload_json FROM session_facts")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert!(stored.iter().all(|fact| !fact.contains("s3cret")));
    let kept = sage_acp_store::kept_answers_for_tests(
        &connection,
        "session-permission",
        &SageServerRequestId::parse("request-question").unwrap(),
    );
    assert_eq!(
        serde_json::to_value(kept).unwrap(),
        serde_json::json!([{"questionId": "framework", "selectedOption": "Vitest"}])
    );
    drop(connection);
    service.shutdown_blocking().unwrap();
}
