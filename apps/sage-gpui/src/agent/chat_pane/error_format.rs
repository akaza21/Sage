//! Semantic turn error classification and calm Sentence-case formatting for transcript banners.
//!
//! Turns raw ACP/harness lifecycle reasons (`TurnTerminalReason`, `ParentShutdown`, stderr details,
//! auth/rate-limit messages) into crisp Linear/T3-style UI copy while preserving the exact raw
//! diagnostic text for the expandable `"Details"` / `"Copy"` drawer.

use sage_acp_protocol::contract::SafeText;
pub use sage_acp_protocol::intent::AuthExpired;
use sage_acp_protocol::lifecycle::{TurnState, TurnTerminalReason};
use sage_acp_store::{TurnProjection, TurnTerminalReasonProjection};
use sage_ui_model::{TurnStopOutcome, TurnViewModel, classify_turn_stop};

use super::error_match::{
    concise_human_summary, contains_any, detect_oauth_refresh_error, extract_exit_code,
    is_auth_error, is_cancelled_message, is_rate_limit_error, sentence_case,
};

/// Returns whether a turn should render its terminal status/error row (including quiet `"Stopped"`
/// rows for user-cancelled turns even when `vm_failed == false` and there is no partial text).
pub fn should_render_turn_terminal_banner(
    vm_failed: bool,
    has_failure_item: bool,
    vm_stopped: bool,
    vm_terminal: bool,
    turn_state: TurnState,
    terminal_reason: Option<&TurnTerminalReasonProjection>,
) -> bool {
    vm_failed
        || has_failure_item
        || vm_stopped
        || turn_state == TurnState::Cancelled
        || terminal_reason.is_some_and(|r| r.kind == TurnTerminalReason::CancelledByUser)
        || (vm_terminal && turn_state != TurnState::Completed && terminal_reason.is_some())
}

pub(super) fn shows_terminal_banner(vm: &TurnViewModel, turn: &TurnProjection) -> bool {
    should_render_turn_terminal_banner(
        vm.failed,
        vm.failure_item_id.is_some(),
        vm.stopped,
        vm.terminal,
        turn.state,
        turn.terminal_reason.as_ref(),
    )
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

/// Classifies a turn's terminal reason / error item into a calm, human-readable presentation.
pub fn format_turn_error(
    reason: Option<&TurnTerminalReasonProjection>,
    item_error: Option<&str>,
    turn_stopped: bool,
    now_ms: i64,
) -> FormattedTurnError {
    format_turn_error_for_harness(reason, item_error, turn_stopped, now_ms, None)
}

/// Classifies a turn's terminal reason / error item using the typed harness display name.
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

/// Classifies a turn terminal banner strictly from the shared typed `classify_turn_stop`
/// mapping (`S-109`), matching the sidebar rail so transcript and sidebar never disagree.
pub fn format_turn_error_for_turn_state(
    turn_state: Option<TurnState>,
    reason: Option<&TurnTerminalReasonProjection>,
    item_error: Option<&str>,
    now_ms: i64,
    harness_display_name: Option<&str>,
) -> FormattedTurnError {
    let kind = reason.map(|r| r.kind);
    let raw_message = item_error
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            reason
                .and_then(|r| r.message.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });
    let remediation = reason
        .and_then(|r| r.remediation.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let resets_at_ms = reason.and_then(|r| r.resets_at_ms).filter(|&ts| ts > 0);
    let details = raw_message.map(str::to_owned);
    let lower = raw_message.unwrap_or("").to_ascii_lowercase();

    match classify_turn_stop(turn_state.unwrap_or(TurnState::Failed), kind) {
        TurnStopOutcome::AppClosed => {
            return make_interrupted("Interrupted when Sage closed", details);
        }
        TurnStopOutcome::CancelledByUser => return make_interrupted("Stopped", details),
        TurnStopOutcome::Interrupted => return make_interrupted("Interrupted", details),
        TurnStopOutcome::Failed => {}
    }

    if let Some(auth_expired) =
        detect_oauth_refresh_error(raw_message, &lower, harness_display_name)
    {
        let title = format_auth_expired_title(&auth_expired);
        let body = remediation
            .and_then(concise_human_summary)
            .unwrap_or_else(|| "Sign in again to resume using this model.".to_owned());
        return FormattedTurnError {
            severity: TurnErrorSeverity::AuthRequired,
            title,
            body: Some(body),
            details,
            show_open_settings: true,
            auth_expired: Some(auth_expired),
        };
    }

    if kind == Some(TurnTerminalReason::AuthRequired) || is_auth_error(&lower) {
        let body = remediation.map(sentence_case).unwrap_or_else(|| {
            "Sign in to this harness in Settings, then retry your prompt.".to_owned()
        });
        return make_formatted(
            TurnErrorSeverity::AuthRequired,
            "Sign-in required",
            Some(body),
            details,
            true,
        );
    }

    if kind == Some(TurnTerminalReason::UsageLimit) || is_rate_limit_error(&lower) {
        let reset_hint = resets_at_ms.map(|ts| format_reset_countdown(ts, now_ms));
        let body = match (reset_hint, remediation) {
            (Some(reset), Some(rem)) => Some(format!("{reset} {}", sentence_case(rem))),
            (Some(reset), None) => Some(reset),
            (None, Some(rem)) => Some(sentence_case(rem)),
            (None, None) => Some(
                "This provider's usage quota is currently exhausted. Try again later.".to_owned(),
            ),
        };
        return make_formatted(
            TurnErrorSeverity::RateLimited,
            "Usage limit reached",
            body,
            details,
            false,
        );
    }

    if turn_state.is_none() && kind.is_none() && is_cancelled_message(&lower) {
        return make_interrupted("Stopped", details);
    }

    format_failure(kind, raw_message, &lower, remediation, details)
}

fn make_interrupted(title: &str, details: Option<String>) -> FormattedTurnError {
    make_formatted(TurnErrorSeverity::Interrupted, title, None, details, false)
}

fn make_formatted(
    severity: TurnErrorSeverity,
    title: &str,
    body: Option<String>,
    details: Option<String>,
    show_open_settings: bool,
) -> FormattedTurnError {
    FormattedTurnError {
        severity,
        title: title.to_owned(),
        body,
        details,
        show_open_settings,
        auth_expired: None,
    }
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

fn make_failure(
    title: &str,
    body: String,
    details: Option<String>,
    settings: bool,
) -> FormattedTurnError {
    make_formatted(
        TurnErrorSeverity::Failure,
        title,
        Some(body),
        details,
        settings,
    )
}

fn format_failure(
    kind: Option<TurnTerminalReason>,
    raw_message: Option<&str>,
    lower: &str,
    remediation: Option<&str>,
    details: Option<String>,
) -> FormattedTurnError {
    if contains_any(
        lower,
        &[
            "lock file is already being held",
            "credential store modify failed",
        ],
    ) {
        return make_failure(
            "Sign-in credentials are busy",
            "Another process is updating your saved sign-in credentials. Wait a moment and click Retry.".to_owned(),
            details,
            false,
        );
    }
    if kind == Some(TurnTerminalReason::RefusedVersion) {
        let body = remediation.map(sentence_case).unwrap_or_else(|| {
            "Update this harness in Settings, then retry your prompt.".to_owned()
        });
        return make_failure("Unsupported harness version", body, details, true);
    }
    if kind == Some(TurnTerminalReason::HarnessExited)
        || contains_any(
            lower,
            &["harness process exited", "process exited with code"],
        )
    {
        let body = remediation.map(sentence_case).unwrap_or_else(|| {
            match extract_exit_code(lower) {
                Some(c) => format!("The agent process stopped unexpectedly (exit code {c}). Retry to start a fresh turn."),
                None => "The agent process stopped unexpectedly. Retry to start a fresh turn.".to_owned(),
            }
        });
        return make_failure("Agent process exited", body, details, false);
    }
    if kind == Some(TurnTerminalReason::Timeout)
        || contains_any(lower, &["timed out", "timeout", "shutdown deadline"])
    {
        let body = remediation.map(sentence_case).unwrap_or_else(|| {
            "The agent took too long to respond. Retry to try again.".to_owned()
        });
        return make_failure("Request timed out", body, details, false);
    }
    if contains_any(
        lower,
        &["durable adapter journal", "adapter journal", "scopeorshape"],
    ) {
        return make_failure(
            "Connection interrupted",
            "The agent's connection reset mid-turn. Retry to continue.".to_owned(),
            details.or_else(|| raw_message.map(str::to_owned)),
            false,
        );
    }
    if kind == Some(TurnTerminalReason::ProtocolError)
        || contains_any(lower, &["stream failed", "protocol error"])
    {
        let body = remediation.map(sentence_case).unwrap_or_else(|| {
            "The agent stream ended before the response completed. Retry to try again.".to_owned()
        });
        return make_failure("Connection interrupted", body, details, false);
    }
    let body = remediation
        .map(sentence_case)
        .or_else(|| raw_message.and_then(concise_human_summary))
        .unwrap_or_else(|| "An unexpected error interrupted this turn.".to_owned());
    make_failure("Turn couldn't finish", body, details, false)
}

/// Formats a future epoch-millisecond reset timestamp relative to `now_ms`.
pub fn format_reset_countdown(resets_at_ms: i64, now_ms: i64) -> String {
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
