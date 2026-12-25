use serde_json::{Value, json};

use sage_acp_core::{
    IntentError, IntentSnapshot, test_support::default_capabilities, validate_base_intent,
};
use sage_acp_protocol::{
    contract::{
        BoundedVec, ProjectGeneration, ProjectionRevision, SafeText, SageChatId, SageProjectId,
        SageRootId,
    },
    intent::{CapabilitySnapshotV1, NormalizedPayload, SafeResourceRef},
    lifecycle::{
        ItemLifecycle, RuntimeEpochState, ServerRequestState, SessionState, TerminalUpdate,
        ToolState, TurnState, classify_terminal,
    },
};
use sage_core::limits::LIMITS;

#[test]
fn ids_text_and_counters_are_bounded_and_canonical() {
    assert!(SageProjectId::parse("").is_err());
    assert!(SageProjectId::parse("a".repeat(513)).is_err());
    assert!(SafeText::<4>::new("value", "five!").is_err());
    assert!(SafeText::<8>::new("value", "a\0b").is_err());
    assert_eq!(
        serde_json::to_string(&ProjectGeneration::ZERO).unwrap(),
        "\"0\""
    );
    assert!(serde_json::from_str::<ProjectGeneration>("\"01\"").is_err());
    assert!(
        ProjectGeneration::new(i64::MAX as u64)
            .unwrap()
            .next()
            .is_err()
    );
    assert!(serde_json::from_str::<BoundedVec<u8, 2>>("[1,2]").is_ok());
    assert!(serde_json::from_str::<BoundedVec<u8, 2>>("[1,2,3]").is_err());
}

#[test]
fn finished_states_never_reopen_and_the_first_terminal_wins() {
    assert!(!SessionState::Closed.can_transition_to(SessionState::Ready));
    assert!(!RuntimeEpochState::Exited.can_transition_to(RuntimeEpochState::Running));
    assert!(!ItemLifecycle::Completed.can_transition_to(ItemLifecycle::Streaming));
    assert!(!ToolState::Completed.can_transition_to(ToolState::Failed));
    assert!(!ServerRequestState::DeclineCommitted.can_transition_to(ServerRequestState::Received));
    assert_eq!(classify_terminal::<u8>(None, &1), TerminalUpdate::Apply);
    assert_eq!(classify_terminal(Some(&1), &1), TerminalUpdate::NoOp);
    assert_eq!(classify_terminal(Some(&1), &2), TerminalUpdate::Conflict);
}

#[test]
fn turn_transitions_match_the_protocol_contract() {
    let contract: Value = serde_json::from_str(include_str!(
        "../../../../tests/testdata/acp/contracts/protocol-contract-v1.json"
    ))
    .unwrap();
    let declared = contract["turnTransitions"].as_object().unwrap();
    let states: Vec<(&String, TurnState)> = declared
        .keys()
        .map(|name| (name, serde_json::from_value(json!(name)).unwrap()))
        .collect();
    assert_eq!(states.len(), 13);
    for (source_name, source) in &states {
        let targets = declared[*source_name].as_array().unwrap();
        for (target_name, target) in &states {
            assert_eq!(
                targets.contains(&json!(target_name)),
                source.can_transition_to(*target),
                "protocol transition drift for {source_name} -> {target_name}"
            );
        }
    }
}

#[test]
fn sqlite_rejects_every_cross_wait_turn_transition() {
    let database = crate::test_support::open_database(std::path::Path::new(":memory:")).unwrap();
    let connection = database.connection();
    connection
        .execute_batch(&format!(
            "INSERT INTO projects(id,name,created_at,updated_at,last_opened_at)
               VALUES('project-a','Project',1,1,1);
             INSERT INTO chats(id,project_id,ordinal,title,created_at,updated_at)
               VALUES('chat-a','project-a',0,'Chat',1,1);
             INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
               capabilities_json,state,residency,created_at,updated_at)
               VALUES('session-a','project-a','chat-a',0,'binding-a','{}','{{}}','active','hot',1,1);
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,
               started_at) VALUES('project-a','chat-a','session-a',1,'running',1);
             INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,created_at,updated_at)
               VALUES('turn-a','project-a','chat-a','session-a',1,0,'intent-a','running',
               'correlated',1,1);",
            "a".repeat(64)
        ))
        .unwrap();
    let set = |state| connection.execute("UPDATE turns SET state=?1 WHERE id='turn-a'", [state]);
    let waiting_states = [
        "waitingModel",
        "waitingTool",
        "waitingApproval",
        "waitingUser",
    ];
    for source in waiting_states {
        set(source).unwrap();
        for target in waiting_states {
            assert_eq!(
                set(target).is_ok(),
                target == source,
                "{source} must not transition directly to {target}"
            );
        }
        set("running").unwrap();
    }
}

#[test]
fn resource_refs_stay_inside_their_root() {
    let reference = |path: &str| SafeResourceRef::new(SageRootId::parse("root-a").unwrap(), path);
    let longest = "a".repeat(LIMITS.wire.relative_path_bytes_native_only as usize);
    for (path, admitted) in [
        ("src/main.rs", true),
        (longest.as_str(), true),
        (&format!("{longest}a"), false),
        ("/tmp/x", false),
        ("C:/tmp/x", false),
        ("a/../b", false),
    ] {
        assert_eq!(reference(path).is_ok(), admitted, "{path}");
    }
}

#[test]
fn payloads_and_capabilities_refuse_unknown_or_oversized_input() {
    let image = |media_type| {
        serde_json::from_value::<NormalizedPayload>(
            json!({"kind": "image", "payload": {"mediaType": media_type, "data": "AAAA"}}),
        )
    };
    let stored = serde_json::to_value(image("image/png").unwrap()).unwrap();
    assert_eq!(stored["payload"]["source"], "agent");
    assert!(image("image/svg+xml").is_err());
    let raw_frame = json!({"kind": "text", "payload": {"text": "safe", "rawFrame": "secret"}});
    assert!(serde_json::from_value::<NormalizedPayload>(raw_frame).is_err());

    let capabilities = |field: &str, value: Value| {
        let mut capabilities = serde_json::to_value(default_capabilities()).unwrap();
        capabilities[field] = value;
        serde_json::from_value::<CapabilitySnapshotV1>(capabilities)
    };
    assert!(capabilities("modelCount", json!(1)).is_ok());
    assert!(capabilities("modelCount", json!(129)).is_err());
    assert!(capabilities("rawProvider", json!({})).is_err());
}

#[test]
fn an_intent_for_another_or_a_changed_chat_is_refused() {
    let revision = |value| ProjectionRevision::new(value).unwrap();
    let shown = IntentSnapshot {
        project_id: SageProjectId::parse("project").unwrap(),
        project_generation: ProjectGeneration::ZERO,
        chat_id: SageChatId::parse("chat").unwrap(),
        projection_revision: revision(7),
        intent_revision: revision(7),
        session_id: None,
        runtime_epoch: None,
        turn_id: None,
        turn_state: None,
        turn_revision: None,
    };
    let validate = |now: IntentSnapshot| {
        validate_base_intent(
            &shown.project_id,
            shown.project_generation,
            &shown.chat_id,
            revision(7),
            &now,
        )
    };
    let mut now = shown.clone();
    now.projection_revision = revision(8);
    assert_eq!(validate(now.clone()), Ok(()));
    now.intent_revision = revision(8);
    assert_eq!(validate(now), Err(IntentError::StaleProjectionRevision));
    now = shown.clone();
    now.projection_revision = revision(6);
    now.intent_revision = revision(6);
    assert_eq!(validate(now), Err(IntentError::StaleProjectionRevision));
    now = shown.clone();
    now.project_id = SageProjectId::parse("other").unwrap();
    assert_eq!(validate(now), Err(IntentError::ForeignProject));
    now = shown.clone();
    now.project_generation = ProjectGeneration::new(4).unwrap();
    assert_eq!(validate(now), Err(IntentError::StaleProjectGeneration));
    now = shown.clone();
    now.chat_id = SageChatId::parse("other").unwrap();
    assert_eq!(validate(now), Err(IntentError::ForeignChat));
}
