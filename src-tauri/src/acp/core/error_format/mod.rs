#[cfg(test)]
mod tests;

use sage_acp_protocol::lifecycle::TurnTerminalReason;
use serde_json::Value;

use crate::acp::core::redaction::text::{clip_display, neutralized};

const HEADLINE_BYTES: usize = 320;
const DETAIL_BYTES: usize = 1024;

const REMEDIATION_AUTH: &str = "Sign in again or verify your credentials, then retry.";
const REMEDIATION_RATE_LIMIT: &str =
    "Rate or quota limit reached. Wait a moment or check your usage limit, then retry.";
const REMEDIATION_OVERLOADED: &str =
    "The model provider is temporarily overloaded. Retry in a moment.";
const REMEDIATION_CONTEXT: &str =
    "Conversation exceeded the model's context window. Compact the chat or start a new one.";
const REMEDIATION_MODEL: &str =
    "The selected model is unavailable or unsupported. Switch models, then retry.";
const REMEDIATION_BUDGET: &str =
    "The turn or spend limit was reached. Start a new chat or raise your limit.";
const REMEDIATION_MAX_TOKENS: &str =
    "Output reached the model's token limit. Ask the agent to continue.";
const REMEDIATION_TIMEOUT: &str =
    "The request timed out before finishing. Check your connection and retry.";
const REMEDIATION_NETWORK: &str =
    "Network connection failed. Check your internet connection and retry.";
const REMEDIATION_REFUSAL: &str =
    "The model declined to fulfill this request. Rephrase your prompt or switch models.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ErrorCategory {
    AuthRequired,
    RateLimit,
    Overloaded,
    ContextWindow,
    ModelUnavailable,
    BudgetOrLimit,
    MaxTokens,
    Timeout,
    Network,
    Refusal,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FormattedError {
    pub(crate) category: ErrorCategory,
    pub(crate) reason: TurnTerminalReason,
    pub(crate) headline: String,
    pub(crate) remediation: Option<&'static str>,
    pub(crate) had_raw_json: bool,
    pub(crate) http_status: Option<u16>,
}

#[derive(Default)]
struct ExtractedPayload {
    http_status: Option<u16>,
    code: Option<String>,
    message: Option<String>,
    had_raw_json: bool,
}

pub(crate) fn format_provider_error(raw: &str) -> FormattedError {
    let cleaned_raw = neutralized(raw, true);
    let trimmed = cleaned_raw.trim();
    let extracted = extract_payload(trimmed);
    let combined = match (&extracted.code, &extracted.message) {
        (Some(code), Some(msg)) => format!("{code} {msg}"),
        (None, Some(msg)) => msg.clone(),
        _ => trimmed.to_owned(),
    };
    let lower = combined.to_ascii_lowercase();
    let category = classify(extracted.http_status, &lower);
    let (reason, remediation) = reason_and_remediation(category);
    let headline = build_headline(category, extracted.http_status, &extracted, trimmed);

    FormattedError {
        category,
        reason,
        headline,
        remediation,
        had_raw_json: extracted.had_raw_json,
        http_status: extracted.http_status,
    }
}

fn classify(http_status: Option<u16>, lower: &str) -> ErrorCategory {
    if is_auth_marker(http_status, lower) {
        return ErrorCategory::AuthRequired;
    }
    if http_status == Some(429)
        || contains_any(
            lower,
            &[
                "rate_limit",
                "rate limit",
                "too many requests",
                "requests per min",
                "tokens per min",
                "quota_exceeded",
                "insufficient_quota",
                "usage limit",
                "hit your limit",
                "limit reached",
            ],
        )
    {
        return ErrorCategory::RateLimit;
    }
    if contains_any(
        lower,
        &[
            "context_length_exceeded",
            "prompt is too long",
            "maximum context length",
            "context window",
            "exceeds the maximum number of tokens",
            "too many tokens",
            "prompt_too_long",
        ],
    ) {
        return ErrorCategory::ContextWindow;
    }
    if http_status == Some(529)
        || matches!(http_status, Some(500 | 502 | 503))
        || contains_any(
            lower,
            &[
                "overloaded_error",
                "overloaded",
                "service unavailable",
                "bad gateway",
                "temporarily busy",
                "internal_server_error",
                "server_error",
            ],
        )
    {
        return ErrorCategory::Overloaded;
    }
    if contains_any(
        lower,
        &[
            "model_not_found",
            "model not found",
            "model is not available",
            "unsupported model",
            "does not exist or you do not have access",
        ],
    ) || (http_status == Some(404) && lower.contains("model"))
    {
        return ErrorCategory::ModelUnavailable;
    }
    if contains_any(
        lower,
        &[
            "budget limit",
            "spend limit",
            "maximum turn limit",
            "max_turns",
            "error_max_budget",
        ],
    ) {
        return ErrorCategory::BudgetOrLimit;
    }
    if contains_any(lower, &["maximum output limit", "max_tokens"]) {
        return ErrorCategory::MaxTokens;
    }
    if matches!(http_status, Some(408 | 504))
        || contains_any(
            lower,
            &[
                "timed out",
                "timeout",
                "deadline exceeded",
                "gateway time-out",
            ],
        )
    {
        return ErrorCategory::Timeout;
    }
    if contains_any(
        lower,
        &[
            "connection reset",
            "connection refused",
            "econnrefused",
            "econnreset",
            "enotfound",
            "etimedout",
            "dns error",
            "network error",
            "failed to fetch",
            "broken pipe",
            "socket hang up",
            "stream disconnected",
            "transport error",
        ],
    ) {
        return ErrorCategory::Network;
    }
    if contains_any(
        lower,
        &[
            "declined to continue",
            "declined to answer",
            "content_filter",
            "safety policy",
        ],
    ) {
        return ErrorCategory::Refusal;
    }
    ErrorCategory::Other
}

fn is_auth_marker(http_status: Option<u16>, lower: &str) -> bool {
    if http_status == Some(401) {
        return true;
    }
    if contains_any(
        lower,
        &[
            "authentication_error",
            "invalid_api_key",
            "invalid api key",
            "invalid x-api-key",
            "oauth token has expired",
            "token has expired",
            "no api key found",
            "use /login",
            "run /login",
            "please log in again",
            "not logged in",
            "unauthorized",
            "unauthenticated",
            "oauth_org_not_allowed",
            "account is on hold",
            "reauthenticationrequired",
        ],
    ) {
        return true;
    }
    http_status == Some(403)
        && contains_any(
            lower,
            &["permission", "auth", "api key", "oauth", "account"],
        )
}

fn reason_and_remediation(category: ErrorCategory) -> (TurnTerminalReason, Option<&'static str>) {
    match category {
        ErrorCategory::AuthRequired => (TurnTerminalReason::AuthRequired, Some(REMEDIATION_AUTH)),
        ErrorCategory::RateLimit => (TurnTerminalReason::Other, Some(REMEDIATION_RATE_LIMIT)),
        ErrorCategory::Overloaded => (TurnTerminalReason::Other, Some(REMEDIATION_OVERLOADED)),
        ErrorCategory::ContextWindow => (TurnTerminalReason::Other, Some(REMEDIATION_CONTEXT)),
        ErrorCategory::ModelUnavailable => (TurnTerminalReason::Other, Some(REMEDIATION_MODEL)),
        ErrorCategory::BudgetOrLimit => (TurnTerminalReason::Other, Some(REMEDIATION_BUDGET)),
        ErrorCategory::MaxTokens => (TurnTerminalReason::Other, Some(REMEDIATION_MAX_TOKENS)),
        ErrorCategory::Timeout => (TurnTerminalReason::Timeout, Some(REMEDIATION_TIMEOUT)),
        ErrorCategory::Network => (TurnTerminalReason::Other, Some(REMEDIATION_NETWORK)),
        ErrorCategory::Refusal => (TurnTerminalReason::Other, Some(REMEDIATION_REFUSAL)),
        ErrorCategory::Other => (TurnTerminalReason::Other, None),
    }
}

fn build_headline(
    category: ErrorCategory,
    status: Option<u16>,
    extracted: &ExtractedPayload,
    trimmed_raw: &str,
) -> String {
    if let Some(msg) = &extracted.message {
        let single_line = first_clean_sentence(msg);
        if !single_line.is_empty() && !looks_like_json(&single_line) {
            let prefix = status
                .filter(|code| *code >= 400 && !single_line.contains(&code.to_string()))
                .and_then(|_| category_label(category));
            return match prefix {
                Some(label) if single_line.len() < 120 => {
                    clip_display(&format!("{label}: {single_line}"), HEADLINE_BYTES)
                }
                _ => clip_display(&single_line, HEADLINE_BYTES),
            };
        }
    }
    if !extracted.had_raw_json && !looks_like_json(trimmed_raw) && !trimmed_raw.is_empty() {
        return clip_display(trimmed_raw, DETAIL_BYTES);
    }
    match (category_label(category), status) {
        (Some(label), Some(code)) => format!("{label} (HTTP {code})."),
        (Some(label), None) => format!("{label}."),
        (None, Some(code)) => format!("The provider returned an error (HTTP {code})."),
        (None, None) => "The model request failed.".to_string(),
    }
}

fn category_label(category: ErrorCategory) -> Option<&'static str> {
    match category {
        ErrorCategory::AuthRequired => Some("Authentication failed"),
        ErrorCategory::RateLimit => Some("Rate limit reached"),
        ErrorCategory::Overloaded => Some("Provider overloaded"),
        ErrorCategory::ContextWindow => Some("Context window exceeded"),
        ErrorCategory::ModelUnavailable => Some("Model unavailable"),
        ErrorCategory::BudgetOrLimit => Some("Limit reached"),
        ErrorCategory::MaxTokens => Some("Output limit reached"),
        ErrorCategory::Timeout => Some("Request timed out"),
        ErrorCategory::Network => Some("Network connection failed"),
        ErrorCategory::Refusal => Some("Request declined"),
        ErrorCategory::Other => None,
    }
}

fn is_error_envelope(value: &Value, http_status: Option<u16>) -> bool {
    http_status.is_some()
        || value.get("error").is_some()
        || value.get("type").and_then(Value::as_str) == Some("error")
        || value.get("statusCode").is_some()
        || value.get("detail").is_some()
}

fn extract_payload(trimmed: &str) -> ExtractedPayload {
    let mut out = ExtractedPayload {
        http_status: find_http_status(trimmed),
        ..Default::default()
    };
    let Some(json_start) = trimmed.find('{') else {
        return out;
    };
    if let Ok(value) = serde_json::from_str::<Value>(&trimmed[json_start..]) {
        if is_error_envelope(&value, out.http_status) {
            out.had_raw_json = true;
            unwrap_json_error(&value, 0, &mut out);
        }
    } else if out.http_status.is_some() || looks_like_error_json(&trimmed[json_start..]) {
        out.had_raw_json = true;
    }
    out
}

fn unwrap_json_error(value: &Value, depth: u8, out: &mut ExtractedPayload) {
    if depth >= 4 {
        return;
    }
    if let Some(status) = value
        .get("status")
        .or_else(|| value.get("statusCode"))
        .and_then(Value::as_u64)
        .and_then(|n| u16::try_from(n).ok())
        .filter(|n| (400..=599).contains(n))
    {
        out.http_status.get_or_insert(status);
    }
    if let Some(code) = value
        .get("code")
        .or_else(|| value.get("type"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "error")
    {
        out.code = Some(code.to_owned());
    }
    if let Some(msg) = value
        .get("message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if let Some(idx) = msg.find('{')
            && let Ok(nested) = serde_json::from_str::<Value>(&msg[idx..])
        {
            unwrap_json_error(&nested, depth + 1, out);
        } else {
            out.message = Some(msg.to_owned());
        }
    }
    if let Some(nested) = value.get("error") {
        unwrap_json_error(nested, depth + 1, out);
    }
    if let Some(raw_meta) = value.pointer("/metadata/raw").and_then(Value::as_str)
        && let Ok(nested) = serde_json::from_str::<Value>(raw_meta)
    {
        unwrap_json_error(&nested, depth + 1, out);
    }
}

fn find_http_status(text: &str) -> Option<u16> {
    for token in text.split(|ch: char| !ch.is_ascii_digit()) {
        if token.len() == 3
            && let Ok(code) = token.parse::<u16>()
            && (400..=599).contains(&code)
        {
            return Some(code);
        }
    }
    None
}

fn first_clean_sentence(msg: &str) -> String {
    msg.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn looks_like_error_json(text: &str) -> bool {
    !text.contains("[redacted]")
        && (text.contains("\"error\"")
            || text.contains("\"type\":\"error\"")
            || text.contains("\"type\": \"error\""))
}

fn looks_like_json(text: &str) -> bool {
    text.trim_start().starts_with('{') || looks_like_error_json(text)
}

fn contains_any(haystack: &str, markers: &[&str]) -> bool {
    markers.iter().any(|marker| haystack.contains(marker))
}
