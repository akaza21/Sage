//! A failed Codex Turn's `codexErrorInfo`, as Codex 0.172.0 sends it, reaches
//! SQLite as the shared terminal reason.

use super::sign_in_tests::migrated_database_with_session;
use super::*;
use crate::acp::bindings::codex::test_identity::{MANAGED_CODEX_HOME, user_agent};
use crate::acp::{
    projection::TurnTerminalReasonProjection,
    runtime::{JournalHandle, ProjectionMailbox, SqliteAdapterBatchJournal},
    store::{DatabaseAcpStore, load_chat_page},
};
use sage_acp_protocol::lifecycle::TurnTerminalReason;

/// Runs one Codex Turn that fails with `info`, returning what the last frame
/// did and the stored state and reason.
fn fail_turn(
    info: serde_json::Value,
) -> (
    Result<bool, AdapterPumpError>,
    String,
    Option<TurnTerminalReasonProjection>,
) {
    runtime().block_on(async {
        let database = migrated_database_with_session("sending", "external-session");
        let mut codex =
            CodexRuntime::fixture_with_identity(Platform::WindowsX86_64, [7; 32], session("one"));
        let init = codex.command(AdapterCommand::Initialize).unwrap();
        codex
            .resolve_egress(init.into_token(), EgressResolution::Queued)
            .unwrap();
        let initialized = codex
            .ingest(
                &codex_frame(serde_json::json!({"id":1,"result":{
                    "userAgent":user_agent("sage", "unknown"),
                    "codexHome":MANAGED_CODEX_HOME,
                    "platformFamily":"windows","platformOs":"windows"
                }})),
                &Mapper,
            )
            .unwrap();
        codex
            .resolve_egress(
                initialized.egress()[0].token().clone(),
                EgressResolution::Queued,
            )
            .unwrap();
        let start = codex
            .command(AdapterCommand::NewSession {
                native_root: r"C:\repo".into(),
                model: None,
            })
            .unwrap();
        codex
            .ingest(
                &codex_frame(serde_json::json!({
                    "id":codex_request_id(&start),"result":{"thread":{"id":"external-session"}}
                })),
                &Mapper,
            )
            .unwrap();
        let prompt = codex
            .command(AdapterCommand::Prompt {
                prompt: Prompt::new("prompt", "Inspect only").unwrap(),
                client_message_id: message(),
                access_mode: sage_acp_protocol::access_mode::SessionAccessMode::ReadOnly,
            })
            .unwrap();
        let intent = session_intent().bind_turn(ActiveTurnIntent {
            turn_id: turn("one"),
            external_turn_id: None,
            client_message_id: message(),
        });
        let (handle, runner) = JournalHandle::new(DatabaseAcpStore::new(database.clone()));
        let task = runner.spawn();
        let mut pump = AdapterPump::new(
            codex,
            SqliteAdapterBatchJournal::new(handle.clone(), intent.clone()),
            Mapper,
            Arc::new(ProjectionMailbox::default()),
            intent,
        )
        .unwrap();
        let turn = serde_json::json!({"id":"turn-B","rootTurnId":null,"items":[],
            "itemsView":"notLoaded","status":"inProgress","error":null,
            "startedAt":1795300000,"completedAt":null,"durationMs":null});
        for (index, frame) in [
            serde_json::json!({"id":codex_request_id(&prompt),"result":{"turn":turn}}),
            serde_json::json!({"method":"turn/started","params":{
                "threadId":"external-session","turn":turn}}),
            serde_json::json!({"method":"item/started","params":{
                "threadId":"external-session","turnId":"turn-B",
                "item":{"id":"echo-1","type":"userMessage","clientId":"message-one"}}}),
        ]
        .into_iter()
        .enumerate()
        {
            pump.push_stdout_chunk(&codex_line(frame), index as i64 + 2)
                .await
                .unwrap();
        }
        let error = serde_json::json!({"message":"The turn failed upstream.",
            "codexErrorInfo":info,"additionalDetails":null,"misalignment":null});
        pump.push_stdout_chunk(
            &codex_line(serde_json::json!({"method":"error","params":{
                "error":error,"willRetry":false,"threadId":"external-session","turnId":"turn-B"
            }})),
            8,
        )
        .await
        .unwrap();
        let mut failed = turn;
        failed["status"] = "failed".into();
        failed["error"] = error;
        failed["completedAt"] = 1795300009.into();
        failed["durationMs"] = 9000.into();
        let last = pump
            .push_stdout_chunk(
                &codex_line(serde_json::json!({
                    "method":"turn/completed","params":{"threadId":"external-session","turn":failed}
                })),
                9,
            )
            .await;
        handle.close_when_drained();
        task.await.unwrap();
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
    let (last, state, reason) = fail_turn(serde_json::json!("unauthorized"));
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
        })
    );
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
            })
        );
    }
}
