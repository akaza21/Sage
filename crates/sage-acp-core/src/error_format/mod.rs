use sage_acp_protocol::lifecycle::TurnTerminalReason;
use serde_json::Value;

use crate::redaction::text::{clip_display, neutralized};

const HEADLINE_BYTES: usize = 320;
const DETAIL_BYTES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCategory {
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
pub struct FormattedError {
    pub category: ErrorCategory,
    pub reason: TurnTerminalReason,
    pub headline: String,
    pub remediation: Option<&'static str>,
    pub had_raw_json: bool,
    pub http_status: Option<u16>,
}

#[derive(Default)]
struct ExtractedPayload {
    http_status: Option<u16>,
    code: Option<String>,
    message: Option<String>,
    had_raw_json: bool,
}

struct KnownError {
    category: ErrorCategory,
    statuses: &'static [u16],
    markers: &'static str,
    label: &'static str,
    remediation: &'static str,
}

pub fn format_provider_error(raw: &str) -> FormattedError {
    let cleaned_raw = neutralized(raw, true);
    let trimmed = cleaned_raw.trim();
    let extracted = extract_payload(trimmed);
    let combined = match (&extracted.code, &extracted.message) {
        (Some(code), Some(msg)) => format!("{code} {msg}"),
        (None, Some(msg)) => msg.clone(),
        _ => trimmed.to_owned(),
    };
    let lower = combined.to_ascii_lowercase();
    let known = KNOWN_ERRORS
        .iter()
        .find(|known| known.matches(extracted.http_status, &lower));
    let category = known.map_or(ErrorCategory::Other, |known| known.category);
    let reason = match category {
        ErrorCategory::AuthRequired => TurnTerminalReason::AuthRequired,
        ErrorCategory::Timeout => TurnTerminalReason::Timeout,
        _ => TurnTerminalReason::Other,
    };
    let headline = build_headline(
        known.map(|known| known.label),
        extracted.http_status,
        &extracted,
        trimmed,
    );

    FormattedError {
        category,
        reason,
        headline,
        remediation: known.map(|known| known.remediation),
        had_raw_json: extracted.had_raw_json,
        http_status: extracted.http_status,
    }
}

const KNOWN_ERRORS: [KnownError; 10] = [
    KnownError {
        category: ErrorCategory::AuthRequired,
        statuses: &[401],
        markers: "authentication_error|invalid_api_key|invalid api key|invalid x-api-key|oauth token has expired|token has expired|no api key found|use /login|run /login|please log in again|not logged in|unauthorized|unauthenticated|oauth_org_not_allowed|account is on hold|reauthenticationrequired",
        label: "Authentication failed",
        remediation: "Sign in again or verify your credentials, then retry.",
    },
    KnownError {
        category: ErrorCategory::RateLimit,
        statuses: &[429],
        markers: "rate_limit|rate limit|too many requests|requests per min|tokens per min|quota_exceeded|insufficient_quota|usage limit|hit your limit|limit reached",
        label: "Rate limit reached",
        remediation: "Rate or quota limit reached. Wait a moment or check your usage limit, then retry.",
    },
    KnownError {
        category: ErrorCategory::ContextWindow,
        statuses: &[],
        markers: "context_length_exceeded|prompt is too long|maximum context length|context window|exceeds the maximum number of tokens|too many tokens|prompt_too_long",
        label: "Context window exceeded",
        remediation: "Conversation exceeded the model's context window. Compact the chat or start a new one.",
    },
    KnownError {
        category: ErrorCategory::Overloaded,
        statuses: &[500, 502, 503, 529],
        markers: "overloaded_error|overloaded|service unavailable|bad gateway|temporarily busy|internal_server_error|server_error",
        label: "Provider overloaded",
        remediation: "The model provider is temporarily overloaded. Retry in a moment.",
    },
    KnownError {
        category: ErrorCategory::ModelUnavailable,
        statuses: &[],
        markers: "model_not_found|model not found|model is not available|unsupported model|does not exist or you do not have access",
        label: "Model unavailable",
        remediation: "The selected model is unavailable or unsupported. Switch models, then retry.",
    },
    KnownError {
        category: ErrorCategory::BudgetOrLimit,
        statuses: &[],
        markers: "budget limit|spend limit|maximum turn limit|max_turns|error_max_budget",
        label: "Limit reached",
        remediation: "The turn or spend limit was reached. Start a new chat or raise your limit.",
    },
    KnownError {
        category: ErrorCategory::MaxTokens,
        statuses: &[],
        markers: "maximum output limit|max_tokens",
        label: "Output limit reached",
        remediation: "Output reached the model's token limit. Ask the agent to continue.",
    },
    KnownError {
        category: ErrorCategory::Timeout,
        statuses: &[408, 504],
        markers: "timed out|timeout|deadline exceeded|gateway time-out",
        label: "Request timed out",
        remediation: "The request timed out before finishing. Check your connection and retry.",
    },
    KnownError {
        category: ErrorCategory::Network,
        statuses: &[],
        markers: "connection reset|connection refused|econnrefused|econnreset|enotfound|etimedout|dns error|network error|failed to fetch|broken pipe|socket hang up|stream disconnected|transport error",
        label: "Network connection failed",
        remediation: "Network connection failed. Check your internet connection and retry.",
    },
    KnownError {
        category: ErrorCategory::Refusal,
        statuses: &[],
        markers: "declined to continue|declined to answer|content_filter|safety policy",
        label: "Request declined",
        remediation: "The model declined to fulfill this request. Rephrase your prompt or switch models.",
    },
];

impl KnownError {
    fn matches(&self, http_status: Option<u16>, lower: &str) -> bool {
        http_status.is_some_and(|status| self.statuses.contains(&status))
            || contains_any(lower, self.markers)
            || match (self.category, http_status) {
                (ErrorCategory::AuthRequired, Some(403)) => {
                    contains_any(lower, "permission|auth|api key|oauth|account")
                }
                (ErrorCategory::ModelUnavailable, Some(404)) => lower.contains("model"),
                _ => false,
            }
    }
}

fn build_headline(
    label: Option<&str>,
    status: Option<u16>,
    extracted: &ExtractedPayload,
    trimmed_raw: &str,
) -> String {
    if let Some(msg) = &extracted.message {
        let single_line = first_clean_sentence(msg);
        if !single_line.is_empty() && !looks_like_json(&single_line) {
            let prefix = status
                .filter(|code| *code >= 400 && !single_line.contains(&code.to_string()))
                .and(label);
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
    match (label, status) {
        (Some(label), Some(code)) => format!("{label} (HTTP {code})."),
        (Some(label), None) => format!("{label}."),
        (None, Some(code)) => format!("The provider returned an error (HTTP {code})."),
        (None, None) => "The model request failed.".to_string(),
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

fn contains_any(haystack: &str, markers: &str) -> bool {
    markers.split('|').any(|marker| haystack.contains(marker))
}
