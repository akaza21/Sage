use super::fixture;
use rusqlite::Connection;
use sage_acp_protocol::contract::{
    ProjectionRevision, RuntimeEpoch, SageAgentSessionId, SageTurnId,
};
use sage_acp_store::{StoreError, append_fact_payload};
use sage_acp_store::{
    TURN_UNDO_PENDING_SQL, TURN_UNDO_RECOVER_PARKED_SQL, TurnUndoneCommand,
    ensure_turn_undo_settled, recover_parked_turn_undos, rollback_turn_undo_intent,
    start_turn_undo_intent,
};

fn assert_fact_seeks(
    connection: &Connection,
    sql: &str,
    values: &[&dyn rusqlite::ToSql],
    seeks: &[(&str, &str, &str)],
) {
    let plan = connection
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap()
        .query_map(values, |row| row.get::<_, String>(3))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .join("\n");
    for (alias, index, key) in seeks {
        assert!(
            plan.lines().any(|step| {
                step.starts_with(&format!("SEARCH {alias} USING INDEX {index} "))
                    && step.contains(key)
            }),
            "{alias} must seek {index} by {key}:\n{plan}"
        );
    }
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
}

#[test]
fn upgrading_a_populated_ledger_seeks_undo_intents_and_recovers_only_the_unsettled_start() {
    let fixture = fixture::Fixture::new();
    fixture.run();
    fixture.turn("turn-1", 0);
    let command = TurnUndoneCommand {
        rewind_turns: Vec::new(),
        project_id: fixture.project.clone(),
        chat_id: fixture.chat.clone(),
        session_id: SageAgentSessionId::parse("session-a").unwrap(),
        runtime_epoch: RuntimeEpoch::new(fixture.epoch() as u64).unwrap(),
        turn_id: SageTurnId::parse("turn-1").unwrap(),
        harness_reverted: false,
        cut_at: None,
        now_millis: 50,
    };
    {
        let mut connection = fixture.database.connection();
        sage_acp_store::rollback_to_version(&connection, 27).unwrap();
        let tx = connection.transaction().unwrap();
        for _ in 0..2048 {
            append_fact_payload(
                &tx,
                fixture.project.as_str(),
                fixture.chat.as_str(),
                "session-a",
                Some("turn-1"),
                "sendIntent",
                "{}",
                ProjectionRevision::new(1).unwrap(),
                20,
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }
    ensure_turn_undo_settled(
        &fixture.database,
        fixture.project.as_str(),
        fixture.chat.as_str(),
    )
    .unwrap();
    start_turn_undo_intent(&fixture.database, &command).unwrap();
    rollback_turn_undo_intent(&fixture.database, &command).unwrap();
    start_turn_undo_intent(&fixture.database, &command).unwrap();
    sage_acp_store::park_session_after_zero_process(
        &fixture.database,
        sage_acp_store::ParkSessionCommand {
            project_id: fixture.project.clone(),
            chat_id: fixture.chat.clone(),
            session_id: command.session_id.clone(),
            runtime_epoch: command.runtime_epoch,
            exit_kind: sage_acp_protocol::contract::RequiredText::new("exitKind", "shutdown")
                .unwrap(),
            now_millis: 60,
        },
    )
    .unwrap();
    let reopened = crate::test_support::open_database(&fixture.root.join("sage.db")).unwrap();
    reopened.connection().execute_batch("ANALYZE").unwrap();
    assert!(matches!(
        ensure_turn_undo_settled(&reopened, fixture.project.as_str(), fixture.chat.as_str()),
        Err(StoreError::Conflict {
            resource: "unsettledUndo"
        })
    ));
    {
        let mut connection = reopened.connection();
        assert_fact_seeks(
            &connection,
            TURN_UNDO_PENDING_SQL,
            &[&fixture.project.as_str(), &fixture.chat.as_str()],
            &[
                (
                    "s",
                    "idx_session_facts_undo_start",
                    "project_id=? AND chat_id=?",
                ),
                ("f", "idx_session_facts_undo_settled", "<expr>=?"),
            ],
        );
        assert_fact_seeks(
            &connection,
            TURN_UNDO_RECOVER_PARKED_SQL,
            &[],
            &[
                ("f", "idx_session_facts_undo_recovery", "kind=?"),
                ("s", "idx_session_facts_undo_settled", "<expr>=?"),
            ],
        );
        assert_eq!(recover_parked_turn_undos(&mut connection, 70).unwrap().0, 1);
        assert_eq!(recover_parked_turn_undos(&mut connection, 80).unwrap().0, 0);
    }
    ensure_turn_undo_settled(&reopened, fixture.project.as_str(), fixture.chat.as_str()).unwrap();
    assert_eq!(fixture.page_turns(), ["turn-1"]);
    let page = sage_acp_store::load_chat_page(
        &reopened.connection(),
        fixture.project.clone(),
        fixture.chat.clone(),
        None,
    )
    .unwrap();
    assert!(page.current_session_id.is_none());
}
