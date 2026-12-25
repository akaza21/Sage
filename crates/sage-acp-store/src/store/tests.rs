use rusqlite::Connection;

use super::{
    test_fixtures::{chat, fixture, live_session, project, start},
    *,
};
use sage_acp_core::Prompt;
use sage_acp_protocol::{
    contract::{ProjectGeneration, RuntimeEpoch, SageAgentSessionId, SageProjectId},
    lifecycle::{DeliveryState, ServerRequestState, TurnState},
    scheduler::RuntimeOwner,
};
use sage_core::limits::LIMITS;

fn session() -> SageAgentSessionId {
    SageAgentSessionId::parse("session-one").unwrap()
}

fn prompt(text: &str) -> PrepareTurnCommand {
    PrepareTurnCommand {
        owner: RuntimeOwner {
            project_id: project(),
            chat_id: chat(),
            session_id: session(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        },
        project_generation: ProjectGeneration::new(3).unwrap(),
        expected_projection_revision: ProjectionRevision::ZERO,
        client_intent_id: ClientIntentId::parse("intent-one").unwrap(),
        prompt: Prompt::new("prompt", text).unwrap(),
        now_millis: 10,
    }
}

fn turn_command(turn: &str) -> TurnMutationCommand {
    TurnMutationCommand {
        owner: RuntimeOwner {
            project_id: project(),
            chat_id: chat(),
            session_id: session(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        },
        turn_id: SageTurnId::parse(turn).unwrap(),
        expected_revision: EntityRevision::ZERO,
        now_millis: 20,
    }
}

fn count(connection: &Connection, table: &str) -> i64 {
    connection
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

/// A turn and the command that addresses its latest revision.
struct Turn {
    connection: Connection,
    command: TurnMutationCommand,
}

impl Turn {
    fn prepared() -> Self {
        let mut connection = live_session();
        let prepared = prepare_turn(&mut connection, prompt("hello")).unwrap();
        Self {
            connection,
            command: turn_command(prepared.turn_id.as_str()),
        }
    }

    fn sending() -> Self {
        let mut turn = Self::prepared();
        turn.send();
        turn
    }

    fn send(&mut self) {
        let sending = begin_send(&mut self.connection, self.command.clone()).unwrap();
        self.command.expected_revision = sending.revision;
    }

    fn observe(&mut self, observation: SendObservation) -> TurnMutation {
        let observed =
            record_send_observation(&mut self.connection, self.command.clone(), observation)
                .unwrap();
        self.command.expected_revision = observed.revision;
        observed
    }

    fn cancel(&mut self, intent: &str) -> Result<TurnMutation, StoreError> {
        let command = BeginCancelCommand {
            turn: self.command.clone(),
            client_intent_id: ClientIntentId::parse(intent).unwrap(),
        };
        begin_cancel(&mut self.connection, command)
    }
}

#[test]
fn a_full_session_keeps_its_history_and_admits_no_turn() {
    let mut connection = live_session();
    connection
        .execute(
            "UPDATE acp_session_usage SET turn_count=?1",
            [LIMITS.durable.turns_per_session as i64],
        )
        .unwrap();
    assert!(matches!(
        prepare_turn(&mut connection, prompt("blocked")),
        Err(StoreError::Capacity {
            resource: "sessionTurns",
            ..
        })
    ));
    assert_eq!(count(&connection, "turns"), 0);
}

#[test]
fn a_harness_turn_runs_without_a_prompt_and_fails_when_the_app_crashes() {
    let mut turn = Turn::prepared();
    turn.observe(SendObservation::ProcessLost);
    let mut connection = turn.connection;
    let command = turn_command("turn-harness");
    let opened = harness_turn::open_harness_turn(&mut connection, &command).unwrap();
    assert_eq!(
        (opened.disposition, opened.state, opened.delivery_state),
        (
            MutationDisposition::Applied,
            TurnState::Running,
            DeliveryState::Correlated
        )
    );
    let stored: (i64, i64, String) = connection
        .query_row(
            "SELECT ordinal,(SELECT COUNT(*) FROM items WHERE turn_id=turns.id),(SELECT state FROM agent_sessions)
             FROM turns WHERE id='turn-harness'",
            [],
            |row| row.try_into(),
        )
        .unwrap();
    assert_eq!(stored, (1, 0, "active".into()));
    let replay = harness_turn::open_harness_turn(&mut connection, &command).unwrap();
    assert_eq!(replay.disposition, MutationDisposition::Duplicate);

    let report = crate::recovery::recover_after_restart(&mut connection, 50).unwrap();
    assert_eq!(
        report.terminal_turn,
        Some((command.turn_id, TurnState::Failed))
    );
    assert!(matches!(
        harness_turn::open_harness_turn(&mut connection, &turn_command("turn-late")),
        Err(StoreError::Conflict(_))
    ));
}

#[test]
fn a_cancel_commits_once_and_keeps_the_delivery_evidence() {
    let mut turn = Turn::sending();
    turn.observe(SendObservation::Correlated);
    let cancelling = turn.cancel("cancel").unwrap();
    assert_eq!(
        (cancelling.disposition, cancelling.state),
        (MutationDisposition::Applied, TurnState::Cancelling)
    );
    assert_eq!(cancelling.delivery_state, DeliveryState::Correlated);

    let replay = turn.cancel("cancel").unwrap();
    assert_eq!(replay.disposition, MutationDisposition::Duplicate);
    assert_eq!(replay.revision, cancelling.revision);
    turn.command.expected_revision = cancelling.revision;
    assert!(matches!(
        turn.cancel("other-cancel"),
        Err(StoreError::Conflict("cancelIntent"))
    ));
    let intents = "session_facts WHERE kind='turnCancelIntent'";
    assert_eq!(count(&turn.connection, intents), 1);
}

#[test]
fn a_cancel_of_an_unsent_stale_or_foreign_turn_is_refused() {
    assert!(matches!(
        Turn::prepared().cancel("cancel"),
        Err(StoreError::InvalidTransition("turnCancel"))
    ));
    let mut turn = Turn::sending();
    turn.command.expected_revision = EntityRevision::ZERO;
    let observed = record_send_observation(
        &mut turn.connection,
        turn.command.clone(),
        SendObservation::PossibleBytes,
    );
    for stale in [observed, turn.cancel("cancel")] {
        assert!(matches!(stale, Err(StoreError::Conflict("turnRevision"))));
    }
    turn.command.turn_id = SageTurnId::parse("turn-foreign").unwrap();
    assert!(matches!(
        turn.cancel("cancel"),
        Err(StoreError::Conflict("turn"))
    ));
}

#[test]
fn a_cancel_that_cannot_record_its_fact_rolls_back() {
    let mut turn = Turn::sending();
    let running = turn.observe(SendObservation::Correlated);
    turn.connection
        .execute_batch(
            "CREATE TRIGGER fail_cancel_intent BEFORE INSERT ON session_facts
             WHEN NEW.kind='turnCancelIntent'
             BEGIN SELECT RAISE(ABORT, 'injected cancel fact failure'); END;",
        )
        .unwrap();
    assert!(matches!(
        turn.cancel("cancel"),
        Err(StoreError::Database(_))
    ));
    let stored: (String, i64, i64) = turn
        .connection
        .query_row(
            "SELECT t.state,t.revision,c.projection_revision FROM turns t JOIN chats c ON c.id=t.chat_id",
            [],
            |row| row.try_into(),
        )
        .unwrap();
    let revision = running.revision.get() as i64;
    let projection = running.projection_revision.get() as i64;
    assert_eq!(stored, ("running".into(), revision, projection));
}

#[test]
fn a_lost_process_ends_the_turn_by_its_delivery_evidence() {
    use DeliveryState as Delivery;
    use SendObservation::{CompleteBytes, Correlated, ProcessLost, ZeroBytes};

    let unsent = Turn::prepared();
    let mut retried = Turn::sending();
    retried.observe(ZeroBytes);
    retried.send();
    retried.observe(ZeroBytes);
    let mut cases = vec![
        ("unsent", unsent, TurnState::Cancelled, Delivery::NotWritten),
        ("retried", retried, TurnState::Failed, Delivery::ZeroBytes),
    ];
    for (case, observation, cancelled, state, delivery) in [
        (
            "written",
            Some(CompleteBytes),
            false,
            TurnState::DeliveryUnknown,
            Delivery::CompleteBytes,
        ),
        (
            "cancelled while writing",
            None,
            true,
            TurnState::DeliveryUnknown,
            Delivery::PossibleBytes,
        ),
        (
            "cancelled before any byte",
            Some(ZeroBytes),
            true,
            TurnState::Cancelled,
            Delivery::ZeroBytes,
        ),
        (
            "cancelled after the write",
            Some(CompleteBytes),
            true,
            TurnState::DeliveryUnknown,
            Delivery::CompleteBytes,
        ),
        (
            "cancelled while running",
            Some(Correlated),
            true,
            TurnState::Interrupted,
            Delivery::Correlated,
        ),
    ] {
        let mut turn = Turn::sending();
        if let Some(observation) = observation {
            turn.observe(observation);
        }
        if cancelled {
            turn.command.expected_revision = turn.cancel("cancel").unwrap().revision;
        }
        cases.push((case, turn, state, delivery));
    }
    for (case, mut turn, state, delivery) in cases {
        let lost = turn.observe(ProcessLost);
        assert_eq!(
            (lost.state, lost.delivery_state),
            (state, delivery),
            "{case}"
        );
        let replay = turn.observe(ProcessLost);
        assert_eq!(replay.disposition, MutationDisposition::Duplicate, "{case}");
        assert_eq!(replay.revision, lost.revision, "{case}");
    }
}

#[test]
fn a_failing_or_mixed_batch_writes_nothing() {
    let mut connection = live_session();
    let conflicting = [
        StoreMutation::PrepareTurn(prompt("first")),
        StoreMutation::PrepareTurn(prompt("second with the same intent")),
    ];
    assert!(matches!(
        commit_batch(&mut connection, &conflicting),
        Err(StoreError::Conflict("clientIntent"))
    ));
    let mut foreign = prompt("foreign");
    foreign.owner.project_id = SageProjectId::parse("project-two").unwrap();
    let prepare = StoreMutation::PrepareTurn(prompt("first"));
    for mixed in [
        [prepare.clone(), StoreMutation::PrepareTurn(foreign)],
        [StoreMutation::LookupTurn(prompt("first")), prepare],
        [
            StoreMutation::StartSession(start(0, "start")),
            StoreMutation::RecoverAfterRestart { now_millis: 20 },
        ],
    ] {
        assert!(
            matches!(
                commit_batch(&mut connection, &mixed),
                Err(StoreError::BatchShape)
            ),
            "{mixed:?}"
        );
    }
    for table in ["turns", "items", "session_facts"] {
        assert_eq!(count(&connection, table), 0, "{table}");
    }
    assert_eq!(count(&connection, "agent_sessions"), 1);
}

#[test]
fn the_first_terminal_state_of_a_turn_wins() {
    let mut turn = Turn::sending();
    turn.observe(SendObservation::PossibleBytes);
    let mut end = |state| {
        apply_turn_terminal(
            &mut turn.connection,
            turn.command.clone(),
            state,
            DeliveryState::PossibleBytes,
        )
    };
    assert_eq!(
        end(TurnState::DeliveryUnknown).unwrap().disposition,
        MutationDisposition::Duplicate
    );
    assert!(matches!(
        end(TurnState::Failed),
        Err(StoreError::TerminalConflict("turn"))
    ));
}

#[test]
fn a_declined_request_advances_in_order_and_its_last_step_replays() {
    let mut fixture = fixture();
    let owner = &fixture.owner;
    let digest = "a".repeat(64);
    fixture
        .connection
        .execute_batch(&format!(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,created_at,updated_at)
             VALUES('permission','project-one','chat-one','session-one','{turn}',1,1,'primary','permissionRequest','started','waitingForApproval','external-one','{{}}',2,'{digest}',0,0);
             INSERT INTO server_requests(id,project_id,chat_id,session_id,turn_id,runtime_epoch,binding_digest,external_request_id,kind,payload_digest_version,payload_digest,state,normalized_payload_json,created_at,updated_at)
             VALUES('request-one','project-one','chat-one','session-one','{turn}',1,'{digest}','external-one','permission',1,'{digest}','received','{{}}',0,0);",
            turn = owner.turn_id.as_str(),
        ))
        .unwrap();
    for (state, disposition) in [
        (
            ServerRequestState::DeclinePending,
            MutationDisposition::Applied,
        ),
        (
            ServerRequestState::DeclineCommitted,
            MutationDisposition::Applied,
        ),
        (
            ServerRequestState::ResponseQueued,
            MutationDisposition::Applied,
        ),
        (
            ServerRequestState::ResolvedDeclined,
            MutationDisposition::Applied,
        ),
        (
            ServerRequestState::ResolvedDeclined,
            MutationDisposition::Duplicate,
        ),
    ] {
        let command = RequestStateCommand {
            owner: RuntimeOwner {
                project_id: project(),
                chat_id: chat(),
                session_id: session(),
                runtime_epoch: owner.owner.runtime_epoch,
            },
            turn_id: owner.turn_id.clone(),
            request_id: SageServerRequestId::parse("request-one").unwrap(),
            state,
            kept_answers: None,
            user_deny_note: None,
            now_millis: 23,
        };
        let mutation = apply_request_state(&mut fixture.connection, command).unwrap();
        assert_eq!(mutation.disposition, disposition, "{state:?}");
    }
}
