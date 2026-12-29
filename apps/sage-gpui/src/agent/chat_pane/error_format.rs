//! Plain words for why a turn ended early.

use sage_acp_protocol::contract::SafeText;
pub use sage_acp_protocol::intent::AuthExpired;
use sage_acp_protocol::lifecycle::{TurnState, TurnTerminalReason};
use sage_acp_store::{TurnProjection, TurnTerminalReasonProjection};
use sage_ui_model::{TurnStopOutcome, TurnViewModel, classify_turn_stop};

pub(crate) use super::error_match::without_code;
use super::error_match::{
    concise_human_summary, contains_any, detect_oauth_refresh_error, extract_exit_code,
    is_auth_error, is_cancelled_message, is_rate_limit_error, sentence_case,
};

/// A turn you stopped shows a quiet row, even without any text.
pub(super) fn shows_terminal_banner(vm: &TurnViewModel, turn: &TurnProjection) -> bool {
    let reason = turn.terminal_reason.as_ref();
    vm.failed
        || vm.failure_item_id.is_some()
        || vm.stopped
        || turn.state == TurnState::Cancelled
        || reason.is_some_and(|reason| reason.kind == TurnTerminalReason::CancelledByUser)
        || (vm.terminal && turn.state != TurnState::Completed && reason.is_some())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnErrorSeverity {
    /// Quiet muted inline row (user cancel, Sage closed / parent shutdown).
    /// Zero red fill, zero red border.
    Interrupted,
    /// Calm amber/muted card for authentication or sign-in errors.
    AuthRequired,
    /// Calm amber/muted card for usage/quota/rate-limit errors.
    RateLimited,
    /// Calm Linear dark card with a subtle danger hairline for runtime/protocol/tool failures.
    Failure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattedTurnError {
    pub severity: TurnErrorSeverity,
    pub title: String,
    pub body: Option<String>,
    pub details: Option<String>,
    pub show_open_settings: bool,
    pub auth_expired: Option<AuthExpired>,
}

pub fn format_turn_error_for_harness(
    reason: Option<&TurnTerminalReasonProjection>,
    item_error: Option<&str>,
    turn_stopped: bool,
    now_ms: i64,
    harness_display_name: Option<&str>,
) -> FormattedTurnError {
    let state = turn_stopped.then_some(TurnState::Cancelled);
    format_turn_error_for_turn_state(state, reason, item_error, now_ms, harness_display_name)
}

/// Uses `classify_turn_stop` like the thread list, so the two never say different things.
pub fn format_turn_error_for_turn_state(
    turn_state: Option<TurnState>,
    reason: Option<&TurnTerminalReasonProjection>,
    item_error: Option<&str>,
    now_ms: i64,
    harness_display_name: Option<&str>,
) -> FormattedTurnError {
    fn said(text: Option<&str>) -> Option<&str> {
        text.map(str::trim).filter(|text| !text.is_empty())
    }
    let kind = reason.map(|reason| reason.kind);
    let message =
        said(item_error).or_else(|| said(reason.and_then(|reason| reason.message.as_deref())));
    let advice = said(reason.and_then(|reason| reason.remediation.as_deref()));
    let lower = message.unwrap_or_default().to_ascii_lowercase();
    let shown = |severity, title: &str, body: Option<String>| FormattedTurnError {
        severity,
        title: title.to_owned(),
        body,
        details: message.map(str::to_owned),
        show_open_settings: severity == TurnErrorSeverity::AuthRequired,
        auth_expired: None,
    };
    let quiet = |title| shown(TurnErrorSeverity::Interrupted, title, None);

    match classify_turn_stop(turn_state.unwrap_or(TurnState::Failed), kind) {
        TurnStopOutcome::AppClosed => return quiet("Interrupted when Sage closed"),
        TurnStopOutcome::CancelledByUser => return quiet("Stopped"),
        TurnStopOutcome::Interrupted => return quiet("Interrupted"),
        TurnStopOutcome::Failed => {}
    }
    if let Some(expired) = detect_oauth_refresh_error(message, &lower, harness_display_name) {
        let body = advice
            .and_then(concise_human_summary)
            .unwrap_or_else(|| "Sign in again to resume using this model.".to_owned());
        let title = format_auth_expired_title(&expired);
        return FormattedTurnError {
            auth_expired: Some(expired),
            ..shown(TurnErrorSeverity::AuthRequired, &title, Some(body))
        };
    }
    if kind == Some(TurnTerminalReason::AuthRequired) || is_auth_error(&lower) {
        let body = advice_or(
            advice,
            "Sign in to this harness in Settings, then retry your prompt.",
        );
        return shown(
            TurnErrorSeverity::AuthRequired,
            "Sign-in required",
            Some(body),
        );
    }
    if kind == Some(TurnTerminalReason::UsageLimit) || is_rate_limit_error(&lower) {
        let resets_at = reason.and_then(|reason| reason.resets_at_ms);
        let reset = resets_at.filter(|&at| at > 0);
        let body = match (reset.map(|at| format_reset_countdown(at, now_ms)), advice) {
            (Some(reset), Some(advice)) => format!("{reset} {}", sentence_case(advice)),
            (Some(reset), None) => reset,
            (None, advice) => advice_or(
                advice,
                "This provider's usage quota is currently exhausted. Try again later.",
            ),
        };
        return shown(
            TurnErrorSeverity::RateLimited,
            "Usage limit reached",
            Some(body),
        );
    }
    if turn_state.is_none() && kind.is_none() && is_cancelled_message(&lower) {
        return quiet("Stopped");
    }
    let (title, body) = failure(kind, message, &lower, advice);
    FormattedTurnError {
        show_open_settings: title == UNSUPPORTED_VERSION,
        ..shown(TurnErrorSeverity::Failure, title, Some(body))
    }
}

fn advice_or(advice: Option<&str>, otherwise: &str) -> String {
    advice.map_or_else(|| otherwise.to_owned(), sentence_case)
}

const UNSUPPORTED_VERSION: &str = "Unsupported harness version";

fn failure(
    kind: Option<TurnTerminalReason>,
    message: Option<&str>,
    lower: &str,
    advice: Option<&str>,
) -> (&'static str, String) {
    use TurnTerminalReason as Kind;
    let ended = |wanted, words: &[&str]| kind == Some(wanted) || contains_any(lower, words);

    let lock = [
        "lock file is already being held",
        "credential store modify failed",
    ];
    if contains_any(lower, &lock) {
        let body = "Another process is updating your saved sign-in credentials. Wait a moment and click Retry.";
        return ("Sign-in credentials are busy", body.to_owned());
    }
    if kind == Some(Kind::RefusedVersion) {
        let body = "Update this harness in Settings, then retry your prompt.";
        return (UNSUPPORTED_VERSION, advice_or(advice, body));
    }
    let exited = ["harness process exited", "process exited with code"];
    if ended(Kind::HarnessExited, &exited) {
        let code = extract_exit_code(lower).map(|code| format!(" (exit code {code})"));
        let body = format!(
            "The agent process stopped unexpectedly{}. Retry to start a fresh turn.",
            code.unwrap_or_default()
        );
        return ("Agent process exited", advice_or(advice, &body));
    }
    if ended(
        Kind::Timeout,
        &["timed out", "timeout", "shutdown deadline"],
    ) {
        let body = "The agent took too long to respond. Retry to try again.";
        return ("Request timed out", advice_or(advice, body));
    }
    if contains_any(lower, &["adapter journal", "scopeorshape"]) {
        let body = "The agent's connection reset mid-turn. Retry to continue.";
        return ("Connection interrupted", body.to_owned());
    }
    if ended(Kind::ProtocolError, &["stream failed", "protocol error"]) {
        let body = "The agent stream ended before the response completed. Retry to try again.";
        return ("Connection interrupted", advice_or(advice, body));
    }
    let body = advice
        .map(sentence_case)
        .or_else(|| message.and_then(concise_human_summary))
        .unwrap_or_else(|| "An unexpected error interrupted this turn.".to_owned());
    ("Could not finish the turn", body)
}

fn format_auth_expired_title(auth: &AuthExpired) -> String {
    match (
        auth.harness_display_name.as_ref().map(SafeText::as_str),
        auth.provider.as_ref().map(SafeText::as_str),
    ) {
        (Some(h), Some(p)) if h.ends_with('s') => format!("{h}' {p} login expired"),
        (Some(h), Some(p)) => format!("{h}'s {p} login expired"),
        (None, Some(p)) => format!("{p} login expired"),
        (Some(h), None) => format!("{h} login expired"),
        (None, None) => "Sign-in required".to_owned(),
    }
}

fn format_reset_countdown(resets_at_ms: i64, now_ms: i64) -> String {
    let delta_secs = resets_at_ms.saturating_sub(now_ms) / 1_000;
    if delta_secs <= 0 {
        return "Quota reset window has passed. Retry now.".to_owned();
    }
    if delta_secs < 60 {
        return "Resets in less than a minute.".to_owned();
    }
    let total_mins = (delta_secs + 59) / 60;
    if total_mins < 60 {
        return format!("Resets in {total_mins}m.");
    }
    let (hours, mins) = (total_mins / 60, total_mins % 60);
    if hours < 24 {
        return if mins == 0 {
            format!("Resets in {hours}h.")
        } else {
            format!("Resets in {hours}h {mins}m.")
        };
    }
    let (days, rem_hours) = (hours / 24, hours % 24);
    if rem_hours == 0 {
        format!("Resets in {days}d.")
    } else {
        format!("Resets in {days}d {rem_hours}h.")
    }
}
