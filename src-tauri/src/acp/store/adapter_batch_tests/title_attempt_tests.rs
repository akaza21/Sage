use super::*;
use crate::acp::store::title_attempt::{self, TitleAttempt};
use sage_acp_protocol::scheduler::RuntimeOwner;

fn running_turn() -> Fixture {
    let fixture = migrated_fixture();
    fixture
        .connection
        .execute_batch(
            "INSERT INTO workbench_tabs(id,project_id,kind,title,position,created_at,updated_at)
           VALUES('title-tab','project-one','chat','Chat: Prompt fallback',0,1,1);
         INSERT INTO chat_tabs(project_id,chat_id,tab_id,attached_at)
           VALUES('project-one','chat-one','title-tab',1);
         UPDATE chats SET title='Chat: Prompt fallback',title_source='prompt',projection_revision=1;",
        )
        .unwrap();
    fixture
}

fn completed() -> Fixture {
    let mut fixture = running_turn();
    let reply = item(&fixture.owner, "final-answer");
    apply_adapter_inbound_batch(
        &mut fixture.connection,
        batch(
            &fixture.owner,
            vec![
                AdapterInboundEvent::Item(reply),
                AdapterInboundEvent::Turn {
                    native_turn_id: None,
                    state: TurnState::Completed,
                    now_millis: 7,
                },
            ],
        ),
    )
    .unwrap();
    fixture
}

#[cfg(feature = "acp-fixture")]
fn database_from_fixture(
    fixture: Fixture,
) -> (sage_db::database::Database, crate::acp::runtime::PumpIntent) {
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    rusqlite::backup::Backup::new(&fixture.connection, &mut database.connection())
        .unwrap()
        .run_to_completion(100, std::time::Duration::ZERO, None)
        .unwrap();
    let owner = fixture.owner;
    let intent = crate::acp::runtime::PumpIntent {
        project_id: owner.project_id,
        chat_id: owner.chat_id,
        session_id: owner.session_id,
        external_session_id: owner.external_session_id,
        runtime_epoch: owner.runtime_epoch,
        binding_digest: [0xaa; 32],
        active_turn: crate::acp::runtime::ActiveTurnIntent::store_minted(owner.turn_id).unwrap(),
    };
    (database, intent)
}

#[cfg(feature = "acp-fixture")]
pub(crate) fn scheduler_fixture() -> (sage_db::database::Database, crate::acp::runtime::PumpIntent)
{
    database_from_fixture(completed())
}

#[cfg(feature = "acp-fixture")]
pub(crate) fn running_scheduler_fixture()
-> (sage_db::database::Database, crate::acp::runtime::PumpIntent) {
    database_from_fixture(running_turn())
}

/// A session whose activation is still under way, in a database: its owner,
/// the capabilities its activation negotiates, and the step that completes it.
#[cfg(feature = "acp-fixture")]
pub(crate) fn activating_fixture() -> (
    sage_db::database::Database,
    RuntimeOwner,
    sage_acp_protocol::intent::CapabilitySnapshotV1,
    impl Fn(&mut rusqlite::Connection),
) {
    let mut connection = setup();
    let started = start_session(&mut connection, start(0, "catalog-start")).unwrap();
    let session_id = started.session_id;
    let epoch = RuntimeEpoch::new(1).unwrap();
    activate_session(
        &mut connection,
        ActivateSessionCommand {
            project_id: project(),
            chat_id: chat(),
            expected_projection_revision: ProjectionRevision::new(1).unwrap(),
            client_intent_id: ClientIntentId::parse("catalog-activate").unwrap(),
            session_id: session_id.clone(),
            runtime_epoch: epoch,
            artifact_digest: "d".repeat(64),
            now_millis: 2,
        },
    )
    .unwrap();
    let database = crate::database::open_database(std::path::Path::new(":memory:")).unwrap();
    rusqlite::backup::Backup::new(&connection, &mut database.connection())
        .unwrap()
        .run_to_completion(100, std::time::Duration::ZERO, None)
        .unwrap();
    let owner = RuntimeOwner {
        project_id: project(),
        chat_id: chat(),
        session_id: session_id.clone(),
        runtime_epoch: epoch,
    };
    let complete = move |connection: &mut rusqlite::Connection| {
        complete_activation(
            connection,
            CompleteActivationCommand {
                project_id: project(),
                chat_id: chat(),
                session_id: session_id.clone(),
                runtime_epoch: epoch,
                binding_digest: "a".repeat(64),
                artifact_digest: "d".repeat(64),
                external_session_id: ExternalId::new("external", "catalog-session").unwrap(),
                capabilities_json: capabilities(),
                now_millis: 3,
            },
        )
        .unwrap();
    };
    let negotiated = serde_json::from_str(&capabilities()).unwrap();
    (database, owner, negotiated, complete)
}

fn claim(fixture: &mut Fixture) -> Option<TitleAttempt> {
    let owner = &fixture.owner;
    match title_attempt::claim(
        &mut fixture.connection,
        RuntimeOwner {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
        },
        owner.turn_id.clone(),
        true,
    )
    .unwrap()
    {
        title_attempt::TitleClaim::Started(attempt) => Some(*attempt),
        _ => None,
    }
}

fn shown(fixture: &Fixture) -> (String, String) {
    fixture
        .connection
        .query_row(
            "SELECT title,title_source FROM chats WHERE id='chat-one'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

#[test]
fn a_durable_claim_spends_one_attempt_across_duplicates_and_reopen() {
    let mut fixture = completed();
    let attempt = claim(&mut fixture).unwrap();
    assert_eq!(attempt.input, "User:\nprompt\nAssistant:\nadapter text");
    assert!(claim(&mut fixture).is_none());
    let mut reopened = rusqlite::Connection::open_in_memory().unwrap();
    rusqlite::backup::Backup::new(&fixture.connection, &mut reopened)
        .unwrap()
        .run_to_completion(100, std::time::Duration::ZERO, None)
        .unwrap();
    fixture.connection = reopened;
    assert!(claim(&mut fixture).is_none());
    assert!(
        title_attempt::apply(
            &mut fixture.connection,
            &attempt,
            "Investigate empty sidebar chats"
        )
        .unwrap()
        .is_some()
    );
    assert_eq!(
        shown(&fixture),
        (
            "Chat: Investigate empty sidebar chats".into(),
            "harness".into()
        )
    );
    assert!(
        title_attempt::apply(
            &mut fixture.connection,
            &attempt,
            "Another late generated title"
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn a_preempted_claim_cannot_apply_after_a_retry_claim_is_admitted() {
    let mut fixture = completed();
    let first = claim(&mut fixture).unwrap();
    assert!(title_attempt::preempt(&mut fixture.connection, &first).unwrap());
    assert!(!title_attempt::preempt(&mut fixture.connection, &first).unwrap());
    let retry = claim(&mut fixture).unwrap();
    assert_eq!(retry.input, "User:\nprompt\nAssistant:\nadapter text");
    assert!(
        title_attempt::apply(
            &mut fixture.connection,
            &first,
            "Investigate empty sidebar chats"
        )
        .unwrap()
        .is_none()
    );
    assert!(
        title_attempt::apply(
            &mut fixture.connection,
            &retry,
            "Investigate empty sidebar chats"
        )
        .unwrap()
        .is_some()
    );
    assert_eq!(
        shown(&fixture),
        (
            "Chat: Investigate empty sidebar chats".into(),
            "harness".into()
        )
    );
}

#[test]
fn pending_title_survives_a_real_park_and_reactivation_with_a_new_epoch() {
    let mut fixture = completed();
    let owner = RuntimeOwner {
        project_id: fixture.owner.project_id.clone(),
        chat_id: fixture.owner.chat_id.clone(),
        session_id: fixture.owner.session_id.clone(),
        runtime_epoch: fixture.owner.runtime_epoch,
    };
    assert!(matches!(
        title_attempt::claim(
            &mut fixture.connection,
            owner.clone(),
            fixture.owner.turn_id.clone(),
            false
        )
        .unwrap(),
        title_attempt::TitleClaim::Pending
    ));
    park_session_after_zero_process(
        &mut fixture.connection,
        ParkSessionCommand {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: owner.runtime_epoch,
            exit_kind: RequiredText::new("exitKind", "idleAfterTurn").unwrap(),
            now_millis: 10,
        },
    )
    .unwrap();
    let revision: i64 = fixture
        .connection
        .query_row("SELECT projection_revision FROM chats", [], |row| {
            row.get(0)
        })
        .unwrap();
    let epoch = RuntimeEpoch::new(2).unwrap();
    activate_session(
        &mut fixture.connection,
        ActivateSessionCommand {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: epoch,
            expected_projection_revision: ProjectionRevision::new(revision as u64).unwrap(),
            client_intent_id: ClientIntentId::parse("title-reactivate").unwrap(),
            artifact_digest: "d".repeat(64),
            now_millis: 11,
        },
    )
    .unwrap();
    complete_activation(
        &mut fixture.connection,
        CompleteActivationCommand {
            project_id: owner.project_id.clone(),
            chat_id: owner.chat_id.clone(),
            session_id: owner.session_id.clone(),
            runtime_epoch: epoch,
            binding_digest: "a".repeat(64),
            artifact_digest: "d".repeat(64),
            external_session_id: fixture.owner.external_session_id.clone(),
            capabilities_json: capabilities(),
            now_millis: 12,
        },
    )
    .unwrap();
    // A stale runtime still cannot claim or publish, even though the exchange
    // from its epoch remains the source for the new runtime's title.
    assert!(matches!(
        title_attempt::claim(
            &mut fixture.connection,
            owner,
            fixture.owner.turn_id.clone(),
            true
        )
        .unwrap(),
        title_attempt::TitleClaim::Stopped
    ));
    fixture.owner.runtime_epoch = epoch;
    fixture
        .connection
        .execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
         client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
         SELECT 'turn-reactivated',project_id,chat_id,session_id,?1,ordinal+1,
         'turn-reactivated','completed','correlated',0,100,100,100 FROM turns WHERE id=?2",
            rusqlite::params![epoch.get() as i64, fixture.owner.turn_id.as_str()],
        )
        .unwrap();
    fixture.owner.turn_id = SageTurnId::parse("turn-reactivated").unwrap();
    let attempt = claim(&mut fixture).expect("historical first exchange is eligible");
    assert_eq!(attempt.input, "User:\nprompt\nAssistant:\nadapter text");
    assert!(
        title_attempt::apply(
            &mut fixture.connection,
            &attempt,
            "Investigate empty sidebar chats"
        )
        .unwrap()
        .is_some()
    );
    assert_eq!(
        shown(&fixture),
        (
            "Chat: Investigate empty sidebar chats".into(),
            "harness".into()
        )
    );
}

#[test]
fn existing_metadata_accepts_short_issue_and_chinese_titles_but_generated_output_does_not() {
    for raw in ["Fix tests", "Fix issue #443", "修复测试失败"] {
        let mut fixture = completed();
        let attempt = claim(&mut fixture).unwrap();
        assert!(
            title_attempt::apply(&mut fixture.connection, &attempt, raw)
                .unwrap()
                .is_none()
        );
        assert!(
            title_attempt::apply_existing(&mut fixture.connection, &attempt, raw)
                .unwrap()
                .is_some()
        );
        assert_eq!(shown(&fixture), (format!("Chat: {raw}"), "harness".into()));
    }
}

#[test]
fn user_fork_and_useful_harness_titles_are_ineligible_and_win_result_races() {
    for source in ["user", "fork", "harness"] {
        let mut fixture = completed();
        let attempt = claim(&mut fixture).unwrap();
        fixture
            .connection
            .execute(
                "UPDATE chats SET title='Chat: Owner title',title_source=?1",
                [source],
            )
            .unwrap();
        assert!(
            title_attempt::apply(
                &mut fixture.connection,
                &attempt,
                "Investigate empty sidebar chats"
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(shown(&fixture), ("Chat: Owner title".into(), source.into()));
        assert!(claim(&mut fixture).is_none());
        let mut before = completed();
        before
            .connection
            .execute("UPDATE chats SET title_source=?1", [source])
            .unwrap();
        assert!(claim(&mut before).is_none());
    }
}

#[test]
fn undo_archive_session_replacement_and_wrong_token_reject_late_results() {
    for change in ["undo", "archive", "session", "token", "epoch"] {
        let mut fixture = completed();
        let mut attempt = claim(&mut fixture).unwrap();
        match change {
            "undo" => {
                let transaction = fixture.connection.transaction().unwrap();
                let revision =
                    facts::next_projection_revision(&transaction, "project-one", "chat-one")
                        .unwrap();
                facts::append_fact_payload(
                    &transaction,
                    "project-one",
                    "chat-one",
                    attempt.owner.session_id.as_str(),
                    Some(attempt.anchor.as_str()),
                    "turnUndone",
                    "{}",
                    revision,
                    8,
                )
                .unwrap();
                transaction.commit().unwrap();
            }
            "archive" => {
                fixture
                    .connection
                    .execute("DELETE FROM chat_tabs", [])
                    .unwrap();
            }
            "session" => {
                fixture
                    .connection
                    .execute("DELETE FROM chat_session_heads", [])
                    .unwrap();
            }
            "token" => {
                attempt.token = "foreign-token".into();
            }
            "epoch" => {
                attempt.owner.runtime_epoch = RuntimeEpoch::new(2).unwrap();
            }
            _ => unreachable!(),
        }
        assert!(
            title_attempt::apply(
                &mut fixture.connection,
                &attempt,
                "Investigate empty sidebar chats"
            )
            .unwrap()
            .is_none(),
            "{change}"
        );
        assert_eq!(
            shown(&fixture),
            ("Chat: Prompt fallback".into(), "prompt".into())
        );
    }
}

#[test]
fn malformed_results_leave_the_local_title_and_only_prompt_and_final_text_are_sent() {
    let mut fixture = completed();
    let attempt = claim(&mut fixture).unwrap();
    for output in [
        "",
        "New conversation",
        "First title\nSecond title",
        "{\"title\":\"Useful generated title\"}",
    ] {
        assert!(
            title_attempt::apply(&mut fixture.connection, &attempt, output)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            shown(&fixture),
            ("Chat: Prompt fallback".into(), "prompt".into())
        );
    }
}

#[test]
fn latest_title_marker_uses_the_turn_kind_index_among_unrelated_history() {
    let mut fixture = completed();
    let attempt = claim(&mut fixture).unwrap();
    fixture.connection.execute_batch(
        "WITH RECURSIVE history(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM history WHERE n<10000)
         INSERT INTO session_facts(project_id,chat_id,session_id,sequence,kind,payload_json,payload_bytes,payload_digest,projection_revision,created_at)
         SELECT 'project-one','chat-one','session-one',100+n,'unrelated','{}',2,
         'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',1,100+n FROM history;
         ANALYZE;"
    ).unwrap();
    assert!(title_attempt::valid(&fixture.connection, &attempt).unwrap());
    let plan = fixture
        .connection
        .prepare(&format!("EXPLAIN QUERY PLAN {}", title_attempt::LATEST_SQL))
        .unwrap()
        .query_map(
            rusqlite::params!["session-one", "turn-one", "chatTitleAttempt"],
            |row| row.get::<_, String>(3),
        )
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
        .join("\n");
    assert!(plan.contains("idx_session_facts_turn"), "{plan}");
    assert!(
        !plan.contains("TEMP B-TREE") && !plan.contains("SCAN session_facts"),
        "{plan}"
    );
    assert!(
        title_attempt::apply(
            &mut fixture.connection,
            &attempt,
            "Investigate empty sidebar chats"
        )
        .unwrap()
        .is_some()
    );
    assert_eq!(
        shown(&fixture),
        (
            "Chat: Investigate empty sidebar chats".into(),
            "harness".into()
        )
    );
}

#[test]
fn turn_start_claim_runs_while_turn_one_is_active_and_blocks_duplicate_completion_or_rename_overwrite()
 {
    let mut fixture = running_turn();
    let owner = RuntimeOwner {
        project_id: fixture.owner.project_id.clone(),
        chat_id: fixture.owner.chat_id.clone(),
        session_id: fixture.owner.session_id.clone(),
        runtime_epoch: fixture.owner.runtime_epoch,
    };
    let title_attempt::TitleClaim::Started(attempt) = title_attempt::claim_started(
        &mut fixture.connection,
        owner.clone(),
        fixture.owner.turn_id.clone(),
        true,
    )
    .unwrap() else {
        panic!("running turn 1 should claim immediately");
    };
    assert_eq!(attempt.input, "User:\nprompt");
    fixture
        .connection
        .execute("UPDATE turns SET state='waitingTool'", [])
        .unwrap();
    assert!(title_attempt::valid(&fixture.connection, &attempt).unwrap());
    assert!(
        title_attempt::apply(
            &mut fixture.connection,
            &attempt,
            "Chat title: Create parallel title swarm",
        )
        .unwrap()
        .is_some()
    );
    assert_eq!(
        shown(&fixture),
        ("Chat: Create parallel title swarm".into(), "harness".into())
    );
    fixture
        .connection
        .execute("UPDATE turns SET state='completed',terminal_at=10", [])
        .unwrap();
    assert!(matches!(
        title_attempt::claim(
            &mut fixture.connection,
            owner,
            fixture.owner.turn_id.clone(),
            true
        )
        .unwrap(),
        title_attempt::TitleClaim::Stopped
    ));

    let mut renamed = running_turn();
    let renamed_owner = RuntimeOwner {
        project_id: renamed.owner.project_id.clone(),
        chat_id: renamed.owner.chat_id.clone(),
        session_id: renamed.owner.session_id.clone(),
        runtime_epoch: renamed.owner.runtime_epoch,
    };
    let title_attempt::TitleClaim::Started(in_flight) = title_attempt::claim_started(
        &mut renamed.connection,
        renamed_owner,
        renamed.owner.turn_id.clone(),
        true,
    )
    .unwrap() else {
        panic!("running turn 1 should claim immediately");
    };
    renamed
        .connection
        .execute(
            "UPDATE chats SET title='Chat: User custom title',title_source='user'",
            [],
        )
        .unwrap();
    assert!(!title_attempt::valid(&renamed.connection, &in_flight).unwrap());
    assert!(
        title_attempt::apply(
            &mut renamed.connection,
            &in_flight,
            "Create parallel title swarm",
        )
        .unwrap()
        .is_none()
    );
    assert_eq!(
        shown(&renamed),
        ("Chat: User custom title".into(), "user".into())
    );
}
