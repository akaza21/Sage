use super::*;
use crate::store::test_fixtures::{completed, running_turn};
use crate::store::title_attempt::{self, TitleAttempt};
use sage_acp_protocol::scheduler::RuntimeOwner;

struct TitleFixture {
    database: sage_db::database::Database,
    owner: AdapterStoreOwner,
}

fn wrap(fixture: Fixture) -> TitleFixture {
    TitleFixture {
        database: crate::store::wrap_in_memory(fixture.connection),
        owner: fixture.owner,
    }
}

fn claim(fixture: &TitleFixture) -> Option<TitleAttempt> {
    let owner = &fixture.owner;
    match title_attempt::claim(
        &fixture.database,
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

fn shown(fixture: &TitleFixture) -> (String, String) {
    fixture
        .database
        .connection()
        .query_row(
            "SELECT title,title_source FROM chats WHERE id='chat-one'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap()
}

#[test]
fn a_durable_claim_spends_one_attempt_across_duplicates_and_reopen() {
    let mut fixture = wrap(completed());
    let attempt = claim(&fixture).unwrap();
    assert_eq!(attempt.input, "User:\nprompt\nAssistant:\nadapter text");
    assert!(claim(&fixture).is_none());
    let mut reopened = rusqlite::Connection::open_in_memory().unwrap();
    {
        let connection = fixture.database.connection();
        rusqlite::backup::Backup::new(&connection, &mut reopened)
            .unwrap()
            .run_to_completion(100, std::time::Duration::ZERO, None)
            .unwrap();
    }
    fixture.database = crate::store::wrap_in_memory(reopened);
    assert!(claim(&fixture).is_none());
    assert!(
        title_attempt::apply(
            &fixture.database,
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
        title_attempt::apply(&fixture.database, &attempt, "Another late generated title")
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_preempted_claim_cannot_apply_after_a_retry_claim_is_admitted() {
    let fixture = wrap(completed());
    let first = claim(&fixture).unwrap();
    assert!(title_attempt::preempt(&fixture.database, &first).unwrap());
    assert!(!title_attempt::preempt(&fixture.database, &first).unwrap());
    let retry = claim(&fixture).unwrap();
    assert_eq!(retry.input, "User:\nprompt\nAssistant:\nadapter text");
    assert!(
        title_attempt::apply(&fixture.database, &first, "Investigate empty sidebar chats")
            .unwrap()
            .is_none()
    );
    assert!(
        title_attempt::apply(&fixture.database, &retry, "Investigate empty sidebar chats")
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
    let mut fixture = wrap(completed());
    let owner = RuntimeOwner {
        project_id: fixture.owner.project_id.clone(),
        chat_id: fixture.owner.chat_id.clone(),
        session_id: fixture.owner.session_id.clone(),
        runtime_epoch: fixture.owner.runtime_epoch,
    };
    assert!(matches!(
        title_attempt::claim(
            &fixture.database,
            owner.clone(),
            fixture.owner.turn_id.clone(),
            false
        )
        .unwrap(),
        title_attempt::TitleClaim::Pending
    ));
    let epoch = RuntimeEpoch::new(2).unwrap();
    {
        let mut connection = fixture.database.connection();
        park_session_after_zero_process(
            &mut connection,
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
        let revision: i64 = connection
            .query_row("SELECT projection_revision FROM chats", [], |row| {
                row.get(0)
            })
            .unwrap();
        activate_session(
            &mut connection,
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
            &mut connection,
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
    }
    // A stale runtime still cannot claim or publish, even though the exchange
    // from its epoch remains the source for the new runtime's title.
    assert!(matches!(
        title_attempt::claim(
            &fixture.database,
            owner,
            fixture.owner.turn_id.clone(),
            true
        )
        .unwrap(),
        title_attempt::TitleClaim::Stopped
    ));
    fixture.owner.runtime_epoch = epoch;
    fixture
        .database
        .connection()
        .execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
         client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
         SELECT 'turn-reactivated',project_id,chat_id,session_id,?1,ordinal+1,
         'turn-reactivated','completed','correlated',0,100,100,100 FROM turns WHERE id=?2",
            rusqlite::params![epoch.get() as i64, fixture.owner.turn_id.as_str()],
        )
        .unwrap();
    fixture.owner.turn_id = SageTurnId::parse("turn-reactivated").unwrap();
    let attempt = claim(&fixture).expect("historical first exchange is eligible");
    assert_eq!(attempt.input, "User:\nprompt\nAssistant:\nadapter text");
    assert!(
        title_attempt::apply(
            &fixture.database,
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
        let fixture = wrap(completed());
        let attempt = claim(&fixture).unwrap();
        assert!(
            title_attempt::apply(&fixture.database, &attempt, raw)
                .unwrap()
                .is_none()
        );
        assert!(
            title_attempt::apply_existing(&fixture.database, &attempt, raw)
                .unwrap()
                .is_some()
        );
        assert_eq!(shown(&fixture), (format!("Chat: {raw}"), "harness".into()));
    }
}

#[test]
fn user_fork_and_useful_harness_titles_are_ineligible_and_win_result_races() {
    for source in ["user", "fork", "harness"] {
        let fixture = wrap(completed());
        let attempt = claim(&fixture).unwrap();
        fixture
            .database
            .connection()
            .execute(
                "UPDATE chats SET title='Chat: Owner title',title_source=?1",
                [source],
            )
            .unwrap();
        assert!(
            title_attempt::apply(
                &fixture.database,
                &attempt,
                "Investigate empty sidebar chats"
            )
            .unwrap()
            .is_none()
        );
        assert_eq!(shown(&fixture), ("Chat: Owner title".into(), source.into()));
        assert!(claim(&fixture).is_none());
        let before = wrap(completed());
        before
            .database
            .connection()
            .execute("UPDATE chats SET title_source=?1", [source])
            .unwrap();
        assert!(claim(&before).is_none());
    }
}

#[test]
fn undo_archive_session_replacement_and_wrong_token_reject_late_results() {
    for change in ["undo", "archive", "session", "token", "epoch"] {
        let fixture = wrap(completed());
        let mut attempt = claim(&fixture).unwrap();
        match change {
            "undo" => {
                let mut connection = fixture.database.connection();
                let transaction = connection.transaction().unwrap();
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
                    .database
                    .connection()
                    .execute("DELETE FROM chat_tabs", [])
                    .unwrap();
            }
            "session" => {
                fixture
                    .database
                    .connection()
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
                &fixture.database,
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
    let fixture = wrap(completed());
    let attempt = claim(&fixture).unwrap();
    for output in [
        "",
        "New conversation",
        "First title\nSecond title",
        "{\"title\":\"Useful generated title\"}",
    ] {
        assert!(
            title_attempt::apply(&fixture.database, &attempt, output)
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
    let fixture = wrap(completed());
    let attempt = claim(&fixture).unwrap();
    fixture.database.connection().execute_batch(
        "WITH RECURSIVE history(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM history WHERE n<10000)
         INSERT INTO session_facts(project_id,chat_id,session_id,sequence,kind,payload_json,payload_bytes,payload_digest,projection_revision,created_at)
         SELECT 'project-one','chat-one','session-one',100+n,'unrelated','{}',2,
         'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',1,100+n FROM history;
         ANALYZE;"
    ).unwrap();
    assert!(title_attempt::valid(&fixture.database, &attempt).unwrap());
    let plan = fixture
        .database
        .connection()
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
            &fixture.database,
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
    let fixture = wrap(running_turn());
    let owner = RuntimeOwner {
        project_id: fixture.owner.project_id.clone(),
        chat_id: fixture.owner.chat_id.clone(),
        session_id: fixture.owner.session_id.clone(),
        runtime_epoch: fixture.owner.runtime_epoch,
    };
    let title_attempt::TitleClaim::Started(attempt) = title_attempt::claim_started(
        &fixture.database,
        owner.clone(),
        fixture.owner.turn_id.clone(),
        true,
    )
    .unwrap() else {
        panic!("running turn 1 should claim immediately");
    };
    assert_eq!(attempt.input, "User:\nprompt");
    fixture
        .database
        .connection()
        .execute("UPDATE turns SET state='waitingTool'", [])
        .unwrap();
    assert!(title_attempt::valid(&fixture.database, &attempt).unwrap());
    assert!(
        title_attempt::apply(
            &fixture.database,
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
        .database
        .connection()
        .execute("UPDATE turns SET state='completed',terminal_at=10", [])
        .unwrap();
    assert!(matches!(
        title_attempt::claim(
            &fixture.database,
            owner,
            fixture.owner.turn_id.clone(),
            true
        )
        .unwrap(),
        title_attempt::TitleClaim::Stopped
    ));

    let renamed = wrap(running_turn());
    let renamed_owner = RuntimeOwner {
        project_id: renamed.owner.project_id.clone(),
        chat_id: renamed.owner.chat_id.clone(),
        session_id: renamed.owner.session_id.clone(),
        runtime_epoch: renamed.owner.runtime_epoch,
    };
    let title_attempt::TitleClaim::Started(in_flight) = title_attempt::claim_started(
        &renamed.database,
        renamed_owner,
        renamed.owner.turn_id.clone(),
        true,
    )
    .unwrap() else {
        panic!("running turn 1 should claim immediately");
    };
    renamed
        .database
        .connection()
        .execute(
            "UPDATE chats SET title='Chat: User custom title',title_source='user'",
            [],
        )
        .unwrap();
    assert!(!title_attempt::valid(&renamed.database, &in_flight).unwrap());
    assert!(
        title_attempt::apply(&renamed.database, &in_flight, "Create parallel title swarm",)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        shown(&renamed),
        ("Chat: User custom title".into(), "user".into())
    );
}
