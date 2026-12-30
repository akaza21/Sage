use crate::{service::AcpService, test_support::turn_undo_fixture::Fixture};
use sage_acp_protocol::contract::{SageAgentSessionId, SageTurnId};
use sage_acp_store::UndoneThread;
use sage_binding_claude::sdk::CLAUDE_SDK_BINDING_ID;

fn running(binding: &str) -> (Fixture, AcpService) {
    let mut caps: sage_acp_protocol::intent::CapabilitySnapshotV1 =
        serde_json::from_str(crate::test_support::turn_undo_fixture::CAPABILITIES).unwrap();
    caps.rewind = sage_binding_claude::sdk::rewind_capability("2.1.326");
    if binding == "checkpoint-fixture" {
        caps.rewind.effects.files = false;
        caps.rewind.targets = sage_acp_protocol::intent::RewindTargets::LatestTurn;
        caps.rewind.on_resume = false;
        caps.rewind.runtime_checkpoint = true;
    }
    let fixture = Fixture::new(binding, &serde_json::to_string(&caps).unwrap());
    let service = AcpService::new(fixture.database.clone()).unwrap();
    fixture.run();
    (fixture, service)
}

fn offer((fixture, service): &(Fixture, AcpService), turn: &str) -> (Option<String>, bool) {
    let page = composed_page(fixture, service);
    let offered = page
        .session_surface
        .and_then(|surface| surface.undo_turn)
        .map(|turn| turn.as_str().to_owned());
    let allowed = service
        .undoable_turn(&fixture.owner(), &SageTurnId::parse(turn).unwrap())
        .unwrap()
        .is_some();
    (offered, allowed)
}

fn composed_page(fixture: &Fixture, service: &AcpService) -> sage_acp_store::AcpChatPage {
    let mut measured = sage_acp_store::load_chat_page_measured(
        &fixture.database,
        fixture.project.clone(),
        fixture.chat.clone(),
        None,
        0,
    )
    .unwrap();
    let size = super::page_bytes::PageBytes::from_measured(measured.sizes.turns_bytes);
    service
        .compose_session_surface(&mut measured, &size)
        .unwrap();
    measured.page
}

#[test]
fn fork_lineage_does_not_withhold_a_capable_conversation_rewind() {
    let claude = running(CLAUDE_SDK_BINDING_ID);
    let fixture = &claude.0;
    fixture.turn("turn-1", 0);
    assert_eq!(offer(&claude, "turn-1"), (Some("turn-1".into()), true));
    fixture
        .database
        .connection()
        .execute_batch(&format!(
            "INSERT INTO chats(id,project_id,ordinal,title,created_at,updated_at)
               VALUES('chat-fork','{project}',9,'Fork',1,1);
             INSERT INTO chat_lineage(child_project_id,child_chat_id,parent_project_id,
               parent_chat_id,source_session_id,source_turn_id,relation,external_operation_id,
               created_at)
             VALUES('{project}','chat-fork','{project}','{chat}','session-a','turn-1',
               'nativeFork',NULL,1);",
            project = fixture.project.as_str(),
            chat = fixture.chat.as_str(),
        ))
        .unwrap();
    assert_eq!(offer(&claude, "turn-1"), (Some("turn-1".into()), true));
}

#[test]
fn a_pre_upgrade_claude_turn_with_an_attachment_keeps_its_uuid_checkpoint_undo() {
    use sage_acp_core::{Prompt, Resource, Resources};
    use sage_acp_store::{record_turn_undone, rewind_has_identity};
    use sage_binding_claude::sdk;
    let (fixture, service) = running(CLAUDE_SDK_BINDING_ID);
    let turn = SageTurnId::parse("turn-00000000-0000-4000-8000-000000000003").unwrap();
    fixture.turn(turn.as_str(), 0);
    let mut prompt = Prompt::new("prompt", "Explain").unwrap();
    prompt.resources = Resources(std::sync::Arc::new(vec![Resource {
        id: "attachment".into(),
        name: "context.txt".into(),
        bytes: b"snapshot-only\n".to_vec(),
    }]));
    fixture.user_prompt(turn.as_str(), &prompt);
    let session = "00000000-0000-4000-8000-000000000090";
    let config = fixture.root.join("profile");
    let directory = config.join("projects").join("project");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join(format!("{session}.jsonl")), concat!(
        "{\"type\":\"user\",\"uuid\":\"00000000-0000-4000-8000-000000000001\",\"parentUuid\":null}\n",
        "{\"type\":\"assistant\",\"uuid\":\"00000000-0000-4000-8000-000000000002\",\"parentUuid\":\"00000000-0000-4000-8000-000000000001\"}\n",
        "{\"type\":\"user\",\"uuid\":\"00000000-0000-4000-8000-000000000003\",\"parentUuid\":\"00000000-0000-4000-8000-000000000002\"}\n"
    )).unwrap();
    let owner = fixture.owner();
    assert!(
        !rewind_has_identity(&fixture.database.connection(), "session-a", turn.as_str()).unwrap()
    );
    let undo = service
        .undoable_turn(&owner, &turn)
        .unwrap()
        .expect("existing last-turn Undo");
    assert!(matches!(
        service.prepare_rewind(&owner, turn.clone(), undo, true, || {
            sdk::resolve_undo(&config, session, turn.as_str())
        }),
        Err(sage_acp_core::SessionControlError::Refused(_))
    ));
    let (command, control) = service
        .prepare_rewind(&owner, turn.clone(), undo, false, || {
            sdk::resolve_undo(&config, session, turn.as_str())
        })
        .unwrap();
    assert_eq!(
        control,
        sage_acp_protocol::session_control::SessionControl::UndoTurn { turn_id: turn }
    );
    assert_eq!(
        command.cut_at.as_deref(),
        Some("00000000-0000-4000-8000-000000000002")
    );
    record_turn_undone(&fixture.database, &command).unwrap();
    assert!(fixture.page_turns().is_empty());
    assert_eq!(
        fixture.pending(),
        Some((command.turn_id.as_str().into(), UndoneThread::Cut))
    );
}

#[test]
fn runtime_checkpoint_undo_is_unavailable_after_restart() {
    let checkpoint = running("checkpoint-fixture");
    checkpoint.0.turn("turn-1", 0);
    assert_eq!(offer(&checkpoint, "turn-1"), (Some("turn-1".into()), true));
    assert!(composed_page(&checkpoint.0, &checkpoint.1).turns.as_slice()[0].conversation_target);
    checkpoint
        .0
        .database
        .connection()
        .execute(
            "UPDATE session_runtime_epochs SET state='exited',terminal_at=20 WHERE state='running'",
            [],
        )
        .unwrap();
    checkpoint.0.run();
    assert_eq!(offer(&checkpoint, "turn-1"), (None, false));
    assert!(!composed_page(&checkpoint.0, &checkpoint.1).turns.as_slice()[0].conversation_target);
}

#[test]
fn runtime_checkpoint_undo_cannot_undo_consecutively() {
    let checkpoint = running("checkpoint-fixture");
    checkpoint.0.turn("turn-1", 0);
    checkpoint.0.turn("turn-2", 1);
    assert_eq!(offer(&checkpoint, "turn-2"), (Some("turn-2".into()), true));
    checkpoint.0.undo_reverted("turn-2");
    assert_eq!(offer(&checkpoint, "turn-1"), (None, false));
    checkpoint.0.turn("turn-3", 2);
    assert_eq!(offer(&checkpoint, "turn-3"), (Some("turn-3".into()), true));
}

#[test]
fn cold_on_resume_session_allows_chained_multi_turn_rewinds() {
    let (fixture, service) = running(CLAUDE_SDK_BINDING_ID);
    let session = SageAgentSessionId::parse("session-a").unwrap();
    let t1 = SageTurnId::parse("turn-00000000-0000-4000-8000-000000000001").unwrap();
    let t2 = SageTurnId::parse("turn-00000000-0000-4000-8000-000000000002").unwrap();
    let t3 = SageTurnId::parse("turn-00000000-0000-4000-8000-000000000003").unwrap();
    for (ordinal, id) in [(0, &t1), (1, &t2), (2, &t3)] {
        fixture.turn(id.as_str(), ordinal);
        let owner = fixture.store_owner(id);
        let mut conn = fixture.database.write_connection().unwrap();
        let tx = conn.transaction().unwrap();
        sage_acp_store::record_native_turn(
            &tx,
            &owner,
            &sage_acp_protocol::intent::ExternalId::new("nativeTurnId", id.as_str()).unwrap(),
            10 + ordinal,
        )
        .unwrap();
        tx.commit().unwrap();
    }
    fixture
        .database
        .connection()
        .execute_batch(
            "UPDATE session_runtime_epochs SET state='exited',terminal_at=50 WHERE state='running';
             UPDATE agent_sessions SET residency='cold' WHERE id='session-a';",
        )
        .unwrap();

    for (turn, cut_at, left, thread) in [
        (
            &t2,
            Some("reply-before-turn-2"),
            vec![t1.as_str()],
            UndoneThread::Cut,
        ),
        (&t1, None, Vec::new(), UndoneThread::Restart),
    ] {
        service
            .rewind_conversation_cold_with(
                &fixture.project,
                &fixture.chat,
                &session,
                turn.clone(),
                |_, _, _| Ok::<_, &str>(cut_at.map(str::to_owned)),
            )
            .unwrap();
        assert_eq!(fixture.page_turns(), left);
        assert_eq!(fixture.pending(), Some((turn.as_str().into(), thread)));
    }
}

#[test]
fn cold_rewind_is_refused_for_non_on_resume_sessions() {
    let (fixture, service) = running("checkpoint-fixture");
    let session = SageAgentSessionId::parse("session-a").unwrap();
    let t1 = SageTurnId::parse("turn-00000000-0000-4000-8000-000000000001").unwrap();
    fixture.turn(t1.as_str(), 0);
    let err = service
        .rewind_conversation_cold_with(&fixture.project, &fixture.chat, &session, t1, |_, _, _| {
            Ok::<_, &str>(None)
        })
        .unwrap_err();
    assert!(matches!(
        err,
        sage_acp_core::SessionControlError::Unavailable
    ));
}
