//! A failed Codex Turn's `codexErrorInfo`, as Codex 0.172.0 sends it, reaches
//! SQLite as the shared terminal reason.

use super::sign_in_tests::migrated_database;
use super::terminal_error_tests::{JournalShutdown, started_codex_turn};
use super::*;
use crate::acp::{
    projection::TurnTerminalReasonProjection,
    runtime::{JournalHandle, ProjectionMailbox, SqliteAdapterBatchJournal},
    store::{DatabaseAcpStore, load_chat_page},
};
use sage_acp_protocol::lifecycle::TurnTerminalReason;

/// Runs one started Codex Turn that fails with `info`, returning what the
/// last frame did and the stored state and reason.
fn fail_turn(
    info: serde_json::Value,
) -> (
    Result<bool, AdapterPumpError>,
    String,
    Option<TurnTerminalReasonProjection>,
) {
    runtime().block_on(async {
        let database = migrated_database();
        let intent = session_intent().bind_turn(ActiveTurnIntent {
            turn_id: turn("one"),
            external_turn_id: Some(ExternalId::new("turn", "external-turn").unwrap()),
            client_message_id: message(),
        });
        let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(database.clone()));
        let shutdown = JournalShutdown(handle.clone());
        let task = runner.spawn();
        let mut pump = AdapterPump::new(
            started_codex_turn(),
            SqliteAdapterBatchJournal::new(handle.clone(), intent.clone()),
            Mapper,
            Arc::new(ProjectionMailbox::default()),
            intent,
        )
        .unwrap();
        let error = serde_json::json!({"message":"The turn failed upstream.",
            "codexErrorInfo":info,"additionalDetails":null,"misalignment":null});
        pump.push_stdout_chunk(&codex_line(serde_json::json!({"method":"error","params":{
            "error":error,"willRetry":false,"threadId":"external-session","turnId":"external-turn"
        }})), 8).await.unwrap();
        let last = pump
            .push_stdout_chunk(
                &codex_line(serde_json::json!({
                    "method":"turn/completed","params":{"threadId":"external-session","turn":{
                        "id":"external-turn","rootTurnId":null,"items":[],"itemsView":"notLoaded",
                        "status":"failed","error":error,"startedAt":1795300000,
                        "completedAt":1795300009,"durationMs":9000}}
                })),
                9,
            )
            .await;
        drop(pump);
        handle.close_when_drained();
        task.await.unwrap();
        drop(shutdown);
        let connection = database.connection();
        let state = connection
            .query_row("SELECT state FROM turns WHERE id='turn-one'", [], |row| {
                row.get(0)
            })
            .unwrap();
        let page = load_chat_page(
            &connection,
            SageProjectId::parse("project-one").unwrap(),
            SageChatId::parse("chat-one").unwrap(),
            None,
        )
        .unwrap();
        let reason = page.turns.as_slice()[0].terminal_reason.clone();
        (last, state, reason)
    })
}

#[test]
fn a_codex_usage_limit_failure_is_stored_with_its_reason_and_remediation() {
    let (last, state, reason) = fail_turn(serde_json::json!("usageLimitExceeded"));
    assert!(last.is_ok());
    assert_eq!(state, "failed");
    assert_eq!(
        reason,
        Some(TurnTerminalReasonProjection {
            kind: TurnTerminalReason::Other,
            message: Some("The turn failed upstream.".to_owned()),
            remediation: Some(
                "You reached your Codex usage limit. Retry after it resets.".to_owned()
            ),
            resets_at_ms: None,
        })
    );
}

#[test]
fn a_codex_stream_disconnect_is_stored_as_a_connection_failure() {
    let (last, _, reason) = fail_turn(serde_json::json!({
        "responseStreamDisconnected": {"httpStatusCode": null}
    }));
    assert!(last.is_ok());
    assert_eq!(
        reason.and_then(|reason| reason.remediation).as_deref(),
        Some("The connection to the model dropped. Check your network, then retry."),
    );
}

#[test]
fn a_codex_sign_in_lost_mid_turn_is_the_shared_sign_in_refusal() {
    for info in [
        serde_json::json!("unauthorized"),
        serde_json::json!({"httpConnectionFailed": {"httpStatusCode": 401}}),
    ] {
        let (last, state, reason) = fail_turn(info);
        assert!(matches!(
            last,
            Err(AdapterPumpError::Refused(NonfatalRefusal::SignIn))
        ));
        assert_eq!(state, "failed");
        assert_eq!(
            reason,
            Some(TurnTerminalReasonProjection {
                kind: TurnTerminalReason::AuthRequired,
                message: Some("The turn failed upstream.".to_owned()),
                remediation: Some("Sign in to Codex again, then retry.".to_owned()),
                resets_at_ms: None,
            })
        );
    }
}

#[test]
fn new_and_unknown_codex_error_info_variants_keep_codex_words() {
    let (_, _, reason) = fail_turn(serde_json::json!("apiKeySpendLimitExceeded"));
    assert_eq!(
        reason.and_then(|reason| reason.remediation).as_deref(),
        Some("An OpenAI spend limit was reached. Raise the limit, then retry."),
    );
    for info in [
        serde_json::json!("bioPolicy"),
        serde_json::json!({"aVariantFromALaterCodex": {"detail": 1}}),
    ] {
        let (last, _, reason) = fail_turn(info);
        assert!(last.is_ok());
        assert_eq!(
            reason,
            Some(TurnTerminalReasonProjection {
                kind: TurnTerminalReason::Other,
                message: Some("The turn failed upstream.".to_owned()),
                remediation: None,
                resets_at_ms: None,
            })
        );
    }
}
