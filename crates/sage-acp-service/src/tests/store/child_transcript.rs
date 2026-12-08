use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId},
    scheduler::RuntimeOwner,
};
use sage_acp_store::{
    ChildTranscriptScope, apply_adapter_inbound_batch, load_earlier_snapshot, load_snapshot,
    persist_snapshot, test_fixtures::batch, test_fixtures::binding, test_fixtures::child_item,
    test_fixtures::migrated_fixture,
};
use sage_binding_codex::test_transcript::child_read as child_read_for_test;

#[test]
fn child_transcript_write_rechecks_binding_and_current_epoch() {
    let mut fixture = migrated_fixture();
    apply_adapter_inbound_batch(
        &mut fixture.connection,
        batch(
            &fixture.owner,
            vec![child_item(&fixture.owner, "activity-one", "child-one")],
        ),
    )
    .unwrap();
    let item_id = binding(&fixture.connection, "activity-one").2;
    let scope = ChildTranscriptScope {
        owner: RuntimeOwner {
            project_id: fixture.owner.project_id.clone(),
            chat_id: fixture.owner.chat_id.clone(),
            session_id: fixture.owner.session_id.clone(),
            runtime_epoch: fixture.owner.runtime_epoch,
        },
        item_id,
        child_thread_id: "child-one".into(),
        parent_thread_id: "adapter-session".into(),
    };
    let wire = br#"{"id":17,"result":{"thread":{"id":"child-one","parentThreadId":"adapter-session","turns":[{"id":"native-turn","status":"completed","itemsView":"full","items":[{"id":"answer","type":"agentMessage","text":"Result","phase":null,"memoryCitation":null}]}]}}}"#;
    let mapper = sage_acp_core::NativeResourceMapper::new([]).unwrap();
    let snapshot = child_read_for_test(wire, 17, "child-one", "adapter-session", &mapper).unwrap();
    #[derive(Debug)]
    struct TestAnchor;
    impl sage_db::database::PathAnchor for TestAnchor {
        fn verify_path(&self, _: &std::path::Path) -> sage_core::error::AppResult<()> {
            Ok(())
        }
    }
    let database = sage_db::database::Database::open(
        std::path::Path::new(":memory:"),
        fixture.connection,
        TestAnchor,
        sage_db::database::DatabaseOptions {
            reader_busy_timeout: std::time::Duration::from_millis(250),
            storage_limits: sage_db::physical_storage::StorageLimits::production(),
        },
    )
    .unwrap();
    assert!(persist_snapshot(&database, &scope, &snapshot, 10).is_ok());
    assert_eq!(
        load_snapshot(&database, &scope).unwrap(),
        Some(snapshot.clone())
    );

    let mut foreign = scope.clone();
    foreign.child_thread_id = "child-two".into();
    assert!(persist_snapshot(&database, &foreign, &snapshot, 11).is_err());
    foreign = scope.clone();
    foreign.parent_thread_id = "other-parent".into();
    assert!(persist_snapshot(&database, &foreign, &snapshot, 11).is_err());
    foreign = scope.clone();
    foreign.item_id = "item-one".into();
    assert!(persist_snapshot(&database, &foreign, &snapshot, 11).is_err());
    foreign = scope.clone();
    foreign.owner.session_id = SageAgentSessionId::parse("session-other").unwrap();
    assert!(persist_snapshot(&database, &foreign, &snapshot, 11).is_err());
    foreign = scope.clone();
    foreign.owner.runtime_epoch = RuntimeEpoch::new(2).unwrap();
    assert!(persist_snapshot(&database, &foreign, &snapshot, 11).is_err());
    database
        .connection()
        .execute(
            "DELETE FROM chat_session_heads WHERE chat_id='chat-one'",
            [],
        )
        .unwrap();
    assert!(load_snapshot(&database, &scope).is_err());
    database.connection().execute(
        "INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at) VALUES('project-one','chat-one','session-one',0,1)", [],
    ).unwrap();
    database.connection().execute(
        "UPDATE session_runtime_epochs SET state='terminating' WHERE session_id='session-one' AND runtime_epoch=1", [],
    ).unwrap();
    assert!(persist_snapshot(&database, &scope, &snapshot, 12).is_err());
    assert!(load_snapshot(&database, &scope).is_err());
    database.connection().execute(
        "UPDATE session_runtime_epochs SET state='exited',terminal_at=12,exit_kind='processExit' WHERE session_id='session-one' AND runtime_epoch=1", [],
    ).unwrap();
    assert_eq!(
        load_earlier_snapshot(&database, &scope).unwrap(),
        Some(snapshot.clone())
    );
    let mut foreign = scope.clone();
    foreign.parent_thread_id = "other-parent".into();
    assert!(
        load_earlier_snapshot(&database, &foreign)
            .unwrap()
            .is_none()
    );
    database
        .connection()
        .execute(
            "DELETE FROM chat_session_heads WHERE chat_id='chat-one'",
            [],
        )
        .unwrap();
    assert!(load_earlier_snapshot(&database, &scope).unwrap().is_none());
    database.connection().execute(
        "INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,installed_at) VALUES('project-one','chat-one','session-one',0,1)", [],
    ).unwrap();
    database.connection().execute(
        "INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at) VALUES('project-one','chat-one','session-one',2,'running',?1,13)",
        ["d".repeat(64)],
    ).unwrap();
    assert!(load_earlier_snapshot(&database, &scope).unwrap().is_none());
}
