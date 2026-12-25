use super::*;
use crate::store::{
    terminalize::recovery_turn_state,
    test_fixtures::{chat, live_session, project},
};
use rusqlite::Connection;
use sage_acp_core::{StderrRing, TreeExit, runtime_lost};
use sage_acp_protocol::{
    contract::{RuntimeEpoch, SageAgentSessionId, SageChatId},
    scheduler::RuntimeOwner,
};

fn running_turn() -> Connection {
    turn_in("running", "correlated")
}

fn turn_in(state: &str, delivery: &str) -> Connection {
    let connection = live_session();
    connection
        .execute(
            "INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,client_intent_id,state,delivery_state,created_at,updated_at)
             VALUES('turn-one','project-one','chat-one','session-one',1,0,'intent-one',?1,?2,0,0)",
            [state, delivery],
        )
        .unwrap();
    connection
}

fn lost(terminal_reason: TurnTerminalOutcome) -> RecoverRuntimeCommand {
    RecoverRuntimeCommand {
        owner: RuntimeOwner {
            project_id: project(),
            chat_id: chat(),
            session_id: SageAgentSessionId::parse("session-one").unwrap(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        },
        terminal_reason,
        now_millis: 50,
    }
}

fn exited(error: Option<&str>) -> TurnTerminalOutcome {
    runtime_lost(TreeExit::Exited { code: Some(1) }, None, error)
}

/// The state, reason and message of the turn.
fn outcome(connection: &Connection) -> [String; 3] {
    connection
        .query_row(
            "SELECT t.state,r.kind,r.message FROM turns t JOIN acp_turn_terminal_reasons r ON r.turn_id=t.id",
            [],
            |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?]),
        )
        .unwrap()
}

#[test]
fn restart_never_replays_a_prompt() {
    let cases = [
        (("queued", "notWritten"), TurnState::Cancelled),
        (("sending", "zeroBytes"), TurnState::Failed),
        (("sending", "writing"), TurnState::DeliveryUnknown),
        (("sending", "completeBytes"), TurnState::DeliveryUnknown),
        (("running", "correlated"), TurnState::Failed),
        (("waitingTool", "correlated"), TurnState::Failed),
    ];
    for ((state, delivery), expected) in cases {
        assert_eq!(recovery_turn_state(state, delivery).unwrap().0, expected);
    }
    assert!(recovery_turn_state("queued", "correlated").is_err());
}

#[test]
fn a_restart_ends_everything_the_lost_runtime_left_open() {
    let mut connection = turn_in("sending", "writing");
    let digest = "a".repeat(64);
    connection
        .execute_batch(&format!(
            "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,payload_digest,created_at,updated_at)
             VALUES('item-one','project-one','chat-one','session-one','turn-one',1,0,'primary','permissionRequest','streaming','waitingForApproval','external','{{}}',2,'{digest}',0,0);
             INSERT INTO session_activities(id,project_id,chat_id,session_id,turn_id,runtime_epoch,external_activity_id,activity_kind,parent_item_id,role,lifecycle,depth,observed_sequence,provenance_json,created_at,updated_at)
             VALUES('activity-one','project-one','chat-one','session-one','turn-one',1,'activity','subagent','item-one','child','active',1,1,'{{}}',0,0);
             INSERT INTO server_requests(id,project_id,chat_id,session_id,turn_id,runtime_epoch,binding_digest,external_request_id,kind,payload_digest_version,payload_digest,state,normalized_payload_json,created_at,updated_at)
             VALUES('request-one','project-one','chat-one','session-one','turn-one',1,'{digest}','external','permission',1,'{digest}','received','{{}}',0,0);"
        ))
        .unwrap();
    let report = recover_after_restart(&mut connection, 50).unwrap();
    assert_eq!(report.recovered_sessions, 1);
    let turn = SageTurnId::parse("turn-one").unwrap();
    assert_eq!(
        report.terminal_turn,
        Some((turn, TurnState::DeliveryUnknown))
    );
    let stored: String = connection
        .query_row(
            "SELECT concat_ws(' ',t.state,t.delivery_state,s.state,s.residency,e.state,e.exit_kind,
                    (SELECT COUNT(*) FROM chat_session_heads),(SELECT COUNT(*) FROM session_facts),
                    i.lifecycle,a.lifecycle,r.state)
             FROM turns t, agent_sessions s, session_runtime_epochs e, items i, session_activities a, server_requests r",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        stored,
        "deliveryUnknown possibleBytes failed cold failed restartRecovery 0 1 failed cancelled resolvedDeclined"
    );
}

#[test]
fn a_crash_in_the_middle_of_a_turn_keeps_a_resumable_conversation() {
    let mut connection = running_turn();
    connection
        .execute(
            "UPDATE agent_sessions SET capabilities_json='{\"resumeSession\":true}'",
            [],
        )
        .unwrap();
    let report = recover_after_restart(&mut connection, 50).unwrap();
    assert!(report.terminal_turn.is_some());
    let stored: (String, String, i64) = connection
        .query_row(
            "SELECT state,residency,(SELECT COUNT(*) FROM chat_session_heads) FROM agent_sessions",
            [],
            |row| row.try_into(),
        )
        .unwrap();
    assert_eq!(stored, ("ready".into(), "cold".into(), 1));
}

fn add_live_trees(connection: &Connection, others: u64) {
    connection
        .execute_batch(&format!(
            "WITH RECURSIVE n(i) AS (SELECT 2 UNION ALL SELECT i+1 FROM n WHERE i<={others})
             INSERT INTO chats(id,project_id,ordinal,title,created_at,updated_at)
             SELECT 'chat-'||i,'project-one',i,'Chat',0,0 FROM n WHERE i<={others}+1;
             INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,capabilities_json,state,residency,created_at,updated_at)
             SELECT 'session-'||c.ordinal,s.project_id,c.id,0,s.binding_id,s.binding_digest,'{{}}','active','hot',0,0
             FROM chats c, agent_sessions s WHERE c.ordinal>0;
             INSERT INTO acp_session_usage
             SELECT project_id,chat_id,id,0,0,0,0,0,0,0 FROM agent_sessions WHERE id<>'session-one';
             INSERT INTO session_runtime_epochs(project_id,chat_id,session_id,runtime_epoch,state,artifact_digest,started_at)
             SELECT s.project_id,s.chat_id,s.id,1,'running',e.artifact_digest,1
             FROM agent_sessions s, session_runtime_epochs e WHERE s.id<>'session-one';"
        ))
        .unwrap();
}

fn running_trees(connection: &Connection) -> Vec<String> {
    connection
        .prepare("SELECT session_id FROM session_runtime_epochs WHERE state='running'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

#[test]
fn a_restart_recovers_every_live_tree_or_none_when_there_are_too_many() {
    let mut connection = running_turn();
    add_live_trees(&connection, 1);
    let report = recover_after_restart(&mut connection, 50).unwrap();
    assert_eq!(report.recovered_sessions, 2);
    assert!(running_trees(&connection).is_empty());

    let limit = sage_core::limits::LIMITS.process.operational_live_trees;
    let mut connection = running_turn();
    add_live_trees(&connection, limit);
    assert!(matches!(
        recover_after_restart(&mut connection, 50),
        Err(StoreError::Corrupt(
            "live runtime trees exceed the bounded limit"
        ))
    ));
    assert_eq!(running_trees(&connection).len() as u64, limit + 1);
}

#[test]
fn a_lost_runtime_ends_only_its_own_tree_and_replays() {
    let mut connection = running_turn();
    add_live_trees(&connection, 1);
    let mut command = lost(TurnTerminalReason::HarnessExited.into());
    command.owner.session_id = SageAgentSessionId::parse("session-foreign").unwrap();
    assert!(matches!(
        recover_runtime_after_zero_process(&mut connection, command.clone()),
        Err(StoreError::Conflict("runtimeRecovery"))
    ));
    command.owner.chat_id = SageChatId::parse("chat-2").unwrap();
    command.owner.session_id = SageAgentSessionId::parse("session-2").unwrap();
    recover_runtime_after_zero_process(&mut connection, command).unwrap();
    assert_eq!(running_trees(&connection), ["session-one"]);

    let first = recover_runtime_after_zero_process(&mut connection, lost(exited(None))).unwrap();
    assert_eq!(first.recovered_sessions, 1);
    let replay = recover_runtime_after_zero_process(
        &mut connection,
        lost(TurnTerminalReason::Timeout.into()),
    )
    .unwrap();
    assert_eq!(replay.recovered_sessions, 0);
    assert_eq!(replay.projection_revision, first.projection_revision);
    assert_eq!(outcome(&connection)[1], "harnessExited");
}

#[test]
fn a_lost_turn_says_why_it_ended() {
    let mut stderr = StderrRing::new(4096, 1024);
    stderr.ingest(b"INFO codex app-server listening\n");
    stderr.ingest(br#"{"jsonrpc":"2.0","id":3,"error":{"code":-32603,"message":"model refused the request"}}"#);
    stderr.ingest(b"\n");
    stderr.ingest(
        br#"{"jsonrpc":"2.0","id":4,"error":{"code":-32000,"message":"usage limit reached"}}"#,
    );
    stderr.ingest(b"\nINFO exiting\n");
    let diagnostic = stderr.safe_diagnostic();
    for (turn, reason, expected) in [
        (
            ("running", "correlated"),
            exited(diagnostic.json_rpc_error_message()),
            [
                "failed",
                "harnessExited",
                "harness process exited with code 1: usage limit reached",
            ],
        ),
        (
            ("running", "correlated"),
            runtime_lost(TreeExit::ProtocolFailure, None, None),
            [
                "failed",
                "protocolError",
                "harness process stream failed before a clean exit",
            ],
        ),
        (
            ("queued", "notWritten"),
            exited(Some("API Error: 529 overloaded")),
            [
                "cancelled",
                "other",
                "harness process stopped before this message was sent",
            ],
        ),
    ] {
        let mut connection = turn_in(turn.0, turn.1);
        recover_runtime_after_zero_process(&mut connection, lost(reason)).unwrap();
        assert_eq!(outcome(&connection), expected);
    }
    let mut connection = running_turn();
    recover_after_restart(&mut connection, 50).unwrap();
    assert_eq!(
        outcome(&connection),
        [
            "failed",
            "appClosed",
            "Sage closed before this turn finished"
        ]
    );
}

#[test]
fn a_reason_the_harness_reported_before_it_was_lost_is_kept() {
    let mut connection = running_turn();
    connection
        .execute(
            "INSERT INTO acp_turn_terminal_reasons(project_id,chat_id,session_id,turn_id,runtime_epoch,kind,message,created_at)
             VALUES('project-one','chat-one','session-one','turn-one',1,'authRequired','Sign in',40)",
            [],
        )
        .unwrap();
    recover_runtime_after_zero_process(&mut connection, lost(exited(None))).unwrap();
    assert_eq!(outcome(&connection), ["failed", "authRequired", "Sign in"]);
}

#[test]
fn only_a_final_harness_error_replaces_the_runtime_loss_message() {
    let runtime_loss = exited(None).message.unwrap();
    for (payload, expected) in [
        (
            r#"{"kind":"error","payload":{"code":"stream","message":"stream disconnected","retryable":false}}"#,
            "stream disconnected",
        ),
        (
            r#"{"kind":"error","payload":{"kind":"attempt","code":"retry","message":"retrying","retryable":true}}"#,
            runtime_loss.as_str(),
        ),
        (
            r#"{"kind":"error","payload":{"kind":"notice","code":"browserMcpUnavailable","message":"no browser tools","retryable":false}}"#,
            runtime_loss.as_str(),
        ),
    ] {
        let mut connection = running_turn();
        connection
            .execute(
                "INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,kind,lifecycle,payload_json,payload_bytes,payload_digest,created_at,updated_at,terminal_at)
                 VALUES('error','project-one','chat-one','session-one','turn-one',1,0,'primary','error','completed',?1,length(?1),?2,0,0,0)",
                [payload, &"e".repeat(64)],
            )
            .unwrap();
        recover_runtime_after_zero_process(&mut connection, lost(exited(None))).unwrap();
        assert_eq!(outcome(&connection)[2], expected, "{payload}");
    }
}

#[test]
fn an_unrecordable_reason_text_never_aborts_recovery() {
    let mut connection = running_turn();
    let malformed = TurnTerminalOutcome {
        reason: TurnTerminalReason::Other,
        message: Some("é".repeat(5000)),
        remediation: Some(" \n ".to_owned()),
        resets_at_ms: None,
    };
    recover_runtime_after_zero_process(&mut connection, lost(malformed)).unwrap();
    assert_eq!(outcome(&connection)[2], "é".repeat(4096));
}
