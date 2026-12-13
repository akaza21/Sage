//! Semantic turn error classification and calm Sentence-case formatting for transcript banners.
//!
//! Turns raw ACP/harness lifecycle reasons (`TurnTerminalReason`, `ParentShutdown`, stderr details,
//! auth/rate-limit messages) into crisp Linear/T3-style UI copy while preserving the exact raw
//! diagnostic text for the expandable `"Details"` / `"Copy"` drawer.

use sage_acp_protocol::lifecycle::TurnTerminalReason;
use sage_acp_store::TurnTerminalReasonProjection;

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
}

/// Classifies a turn's terminal reason / error item into a calm, human-readable presentation.
pub fn format_turn_error(
    reason: Option<&TurnTerminalReasonProjection>,
    item_error: Option<&str>,
    turn_stopped: bool,
    now_ms: i64,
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

    if is_sage_closed_interruption(&lower) {
        return FormattedTurnError {
            severity: TurnErrorSeverity::Interrupted,
            title: "Interrupted when Sage closed".to_owned(),
            body: None,
            details,
            show_open_settings: false,
        };
    }

    if kind == Some(TurnTerminalReason::CancelledByUser) {
        return FormattedTurnError {
            severity: TurnErrorSeverity::Interrupted,
            title: "Stopped".to_owned(),
            body: None,
            details,
            show_open_settings: false,
        };
    }

    if kind == Some(TurnTerminalReason::AuthRequired) || is_auth_error(&lower) {
        return FormattedTurnError {
            severity: TurnErrorSeverity::AuthRequired,
            title: "Sign-in required".to_owned(),
            body: Some(remediation.map(sentence_case).unwrap_or_else(|| {
                "Sign in to this harness in Settings, then retry your prompt.".to_owned()
            })),
            details,
            show_open_settings: true,
        };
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
        return FormattedTurnError {
            severity: TurnErrorSeverity::RateLimited,
            title: "Usage limit reached".to_owned(),
            body,
            details,
            show_open_settings: false,
        };
    }

    if turn_stopped || is_cancelled_message(&lower) {
        return FormattedTurnError {
            severity: TurnErrorSeverity::Interrupted,
            title: "Stopped".to_owned(),
            body: None,
            details,
            show_open_settings: false,
        };
    }

    format_failure(kind, raw_message, &lower, remediation, details)
}

fn format_failure(
    kind: Option<TurnTerminalReason>,
    raw_message: Option<&str>,
    lower: &str,
    remediation: Option<&str>,
    details: Option<String>,
) -> FormattedTurnError {
    if kind == Some(TurnTerminalReason::RefusedVersion) {
        return FormattedTurnError {
            severity: TurnErrorSeverity::Failure,
            title: "Unsupported harness version".to_owned(),
            body: Some(remediation.map(sentence_case).unwrap_or_else(|| {
                "Update this harness in Settings, then retry your prompt.".to_owned()
            })),
            details,
            show_open_settings: true,
        };
    }

    if kind == Some(TurnTerminalReason::HarnessExited)
        || lower.contains("harness process exited")
        || lower.contains("process exited with code")
    {
        let body = remediation.map(sentence_case).unwrap_or_else(|| {
            if let Some(code) = extract_exit_code(lower) {
                format!(
                    "The agent process stopped unexpectedly (exit code {code}). Retry to start a fresh turn."
                )
            } else {
                "The agent process stopped unexpectedly. Retry to start a fresh turn.".to_owned()
            }
        });
        return FormattedTurnError {
            severity: TurnErrorSeverity::Failure,
            title: "Agent process exited".to_owned(),
            body: Some(body),
            details,
            show_open_settings: false,
        };
    }

    if kind == Some(TurnTerminalReason::Timeout)
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("shutdown deadline")
    {
        return FormattedTurnError {
            severity: TurnErrorSeverity::Failure,
            title: "Request timed out".to_owned(),
            body: Some(remediation.map(sentence_case).unwrap_or_else(|| {
                "The agent took too long to respond. Retry to try again.".to_owned()
            })),
            details,
            show_open_settings: false,
        };
    }

    if kind == Some(TurnTerminalReason::ProtocolError)
        || lower.contains("stream failed")
        || lower.contains("protocol error")
    {
        return FormattedTurnError {
            severity: TurnErrorSeverity::Failure,
            title: "Connection interrupted".to_owned(),
            body: Some(remediation.map(sentence_case).unwrap_or_else(|| {
                "The agent stream ended before the response completed. Retry to try again."
                    .to_owned()
            })),
            details,
            show_open_settings: false,
        };
    }

    let body = remediation
        .map(sentence_case)
        .or_else(|| raw_message.and_then(concise_human_summary))
        .unwrap_or_else(|| "An unexpected error interrupted this turn.".to_owned());

    FormattedTurnError {
        severity: TurnErrorSeverity::Failure,
        title: "Turn couldn't finish".to_owned(),
        body: Some(body),
        details,
        show_open_settings: false,
    }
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
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if hours < 24 {
        return if mins == 0 {
            format!("Resets in {hours}h.")
        } else {
            format!("Resets in {hours}h {mins}m.")
        };
    }
    let days = hours / 24;
    let rem_hours = hours % 24;
    if rem_hours == 0 {
        format!("Resets in {days}d.")
    } else {
        format!("Resets in {days}d {rem_hours}h.")
    }
}

fn is_sage_closed_interruption(lower: &str) -> bool {
    lower.contains("stopped by sage before this turn finished")
        || lower.contains("sage closed before this turn finished")
        || lower.contains("stopped before this turn finished")
        || lower.contains("terminated by sage")
        || lower.contains("parent shutdown")
        || lower.contains("parentshutdown")
}

fn is_cancelled_message(lower: &str) -> bool {
    lower.contains("cancelled") || lower.contains("canceled")
}

fn is_auth_error(lower: &str) -> bool {
    let auth_kw = lower.contains("auth")
        && (lower.contains("required")
            || lower.contains("failed")
            || lower.contains("expired")
            || lower.contains("invalid")
            || lower.contains("unauthenticated"));
    auth_kw
        || lower.contains("sign in")
        || lower.contains("sign-in")
        || lower.contains("not logged in")
        || lower.contains("login required")
        || lower.contains("please log in")
        || lower.contains("token expired")
        || lower.contains("expired token")
        || lower.contains("invalid api key")
        || (lower.contains("api key") && lower.contains("missing"))
        || lower.contains("unauthorized")
        || lower.contains("http 401")
        || lower.contains("status 401")
        || lower.contains("401 ")
        || lower.ends_with(" 401")
}

fn is_rate_limit_error(lower: &str) -> bool {
    lower.contains("rate limit")
        || lower.contains("rate-limit")
        || lower.contains("ratelimit")
        || lower.contains("usage limit")
        || lower.contains("quota")
        || lower.contains("too many requests")
        || lower.contains("429")
        || (lower.contains("capacity") && lower.contains("limit"))
}

fn extract_exit_code(lower: &str) -> Option<i32> {
    let after = lower
        .split("with code ")
        .nth(1)
        .or_else(|| lower.split("exit code ").nth(1))?;
    let token = after
        .split(|c: char| !c.is_ascii_digit() && c != '-')
        .next()?;
    token.parse::<i32>().ok()
}

fn concise_human_summary(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('\n')
        || trimmed.chars().count() > 140
        || trimmed.contains('{')
        || trimmed.contains("stack backtrace")
        || trimmed.contains("panicked at")
    {
        return None;
    }
    Some(sentence_case(trimmed))
}

fn sentence_case(text: &str) -> String {
    let trimmed = text.trim();
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(trimmed.len());
    out.extend(first.to_uppercase());
    out.push_str(chars.as_str());
    out
}
