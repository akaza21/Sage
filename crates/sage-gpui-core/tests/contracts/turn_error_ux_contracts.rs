use sage_acp_protocol::lifecycle::{TurnState, TurnTerminalReason};
use sage_acp_store::{TurnStatus, TurnTerminalReasonProjection};
use sage_gpui_core::agent_shared::error_format::{
    TurnErrorSeverity, format_turn_error_for_harness, format_turn_error_for_turn_state,
};
use sage_ui_model::{RailSessionStatus, project_chat_rail_status};

fn reason(kind: TurnTerminalReason, message: Option<&str>) -> TurnTerminalReasonProjection {
    TurnTerminalReasonProjection {
        kind,
        message: message.map(str::to_owned),
        remediation: None,
        resets_at_ms: None,
    }
}

#[test]
fn a_turn_that_ended_early_says_why() {
    use TurnErrorSeverity::{AuthRequired, Failure, Interrupted, RateLimited};
    use TurnTerminalReason as Kind;

    let expired_login = "OAuth refresh failed for anthropic: Anthropic token [redacted] request failed.\n\
        at postJson ([path])\n\
        at process.processTicksAndRejections (node:internal/process/task_queues:103:5)";
    for (kind, message, severity, title) in [
        (
            Kind::AppClosed,
            "Sage closed before this turn finished",
            Interrupted,
            "Interrupted when Sage closed",
        ),
        (Kind::CancelledByUser, "cancelled", Interrupted, "Stopped"),
        (
            Kind::AuthRequired,
            "oauth token expired",
            AuthRequired,
            "Sign-in required",
        ),
        (
            Kind::Other,
            "HTTP 401 unauthorized: please sign in again",
            AuthRequired,
            "Sign-in required",
        ),
        (
            Kind::Other,
            expired_login,
            AuthRequired,
            "Anthropic login expired",
        ),
        (
            Kind::Other,
            "API returned status 429 from upstream",
            RateLimited,
            "Usage limit reached",
        ),
        (
            Kind::Other,
            "Used 4290 tokens in this turn",
            Failure,
            "Could not finish the turn",
        ),
        (
            Kind::HarnessExited,
            "harness process exited with code 137",
            Failure,
            "Agent process exited",
        ),
        (
            Kind::Other,
            "Error: Lock file is already being held at auth.json.lock",
            Failure,
            "Sign-in credentials are busy",
        ),
    ] {
        let shown =
            format_turn_error_for_harness(Some(&reason(kind, Some(message))), None, false, 0, None);
        assert_eq!(
            (shown.severity, shown.title.as_ref()),
            (severity, title),
            "{message}"
        );
        assert_eq!(shown.details.as_deref(), Some(message));
        assert_eq!(shown.show_open_settings, severity == AuthRequired);
        let body = shown.body.unwrap_or_default();
        assert!(!body.contains("processTicksAndRejections"), "{body}");
    }

    let advice = "Auto mode could not check some of the actions that Claude tried in this turn, so \
        none of them ran. Wait a moment and try again, or use another permission mode.";
    let coded = format!("{advice} [auto_mode_unchecked]");
    let shown = format_turn_error_for_harness(None, Some(&coded), false, 0, None);
    assert_eq!(shown.body.as_deref(), Some(advice));

    let limit = TurnTerminalReasonProjection {
        resets_at_ms: Some(90 * 60 * 1_000),
        ..reason(Kind::UsageLimit, None)
    };
    let shown = format_turn_error_for_harness(Some(&limit), None, false, 0, None);
    assert_eq!(shown.body.as_deref(), Some("Resets in 1h 30m."));
}

#[test]
fn a_chat_and_its_sidebar_row_agree_on_how_the_turn_ended() {
    use TurnTerminalReason as Kind;

    for (state, kind, message, severity, status) in [
        (
            TurnState::Failed,
            Some(Kind::Other),
            Some("upstream request canceled by host"),
            TurnErrorSeverity::Failure,
            RailSessionStatus::Failed,
        ),
        (
            TurnState::Failed,
            Some(Kind::CancelledByUser),
            None,
            TurnErrorSeverity::Interrupted,
            RailSessionStatus::Idle,
        ),
        (
            TurnState::Interrupted,
            None,
            None,
            TurnErrorSeverity::Interrupted,
            RailSessionStatus::Interrupted,
        ),
        (
            TurnState::Failed,
            Some(Kind::AppClosed),
            Some("Sage closed"),
            TurnErrorSeverity::Interrupted,
            RailSessionStatus::Interrupted,
        ),
    ] {
        let ended = kind.map(|kind| reason(kind, message));
        let shown = format_turn_error_for_turn_state(Some(state), ended.as_ref(), message, 0, None);
        let row = project_chat_rail_status(Some(&TurnStatus {
            state,
            updated_at: 2_000,
            created_at: 1_000,
            terminal_at: Some(2_000),
            sign_in: false,
            background: false,
            interrupted_on_close: kind == Some(Kind::AppClosed),
            terminal_reason: kind,
        }));
        assert_eq!(
            (shown.severity, row.status),
            (severity, status),
            "{state:?} {kind:?}"
        );
    }
}
