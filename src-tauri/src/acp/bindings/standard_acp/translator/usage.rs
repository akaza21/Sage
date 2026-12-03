//! Per-turn token accounting (`AdapterEvent::TurnSpend` with Gemini
//! `cachedReadTokens` clamping) and normalized rate-limit / quota failure
//! classification (`UsageLimitNotice` + `TurnTerminalReason::UsageLimit`).

use serde_json::{Map, Value};

use sage_acp_protocol::{
    contract::RequiredText,
    intent::session_event::{SessionNotice, SessionNoticeLevel, UsageLimitNotice},
    usage::TurnSpendReport,
};

use super::super::runtime::parse_rfc3339_seconds;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UsageLimitClassification {
    pub(crate) message: String,
    pub(crate) resets_at_secs: Option<i64>,
    pub(crate) resets_at_ms: Option<i64>,
}

/// Extracts a normalized per-turn `TurnSpendReport` from a `session/prompt`
/// JSON-RPC `result` object, clamping Gemini/ACP `cachedReadTokens` so
/// `cache_read_tokens <= input_tokens` always holds without underflow.
pub(crate) fn extract_turn_spend(result: &Value) -> Option<TurnSpendReport> {
    let usage = result.get("usage").and_then(Value::as_object)?;
    let raw_input = u64_field(usage, &["inputTokens", "input_tokens"]).unwrap_or(0);
    let raw_output = u64_field(usage, &["outputTokens", "output_tokens"]).unwrap_or(0);
    let raw_cached_read = u64_field(
        usage,
        &["cachedReadTokens", "cacheReadTokens", "cache_read_tokens"],
    )
    .unwrap_or(0);
    let cache_write_tokens = u64_field(
        usage,
        &[
            "cachedWriteTokens",
            "cacheWriteTokens",
            "cache_write_tokens",
        ],
    )
    .unwrap_or(0);
    let thought_tokens = u64_field(usage, &["thoughtTokens", "thought_tokens"]).unwrap_or(0);
    let total_tokens = u64_field(usage, &["totalTokens", "total_tokens"]);
    let cost_usd = usage
        .get("costUsd")
        .or_else(|| usage.get("cost_usd"))
        .and_then(Value::as_f64);

    // Gemini / ACP `cachedReadTokens` normalization: ensure cached reads never
    // exceed input tokens (zero underflow, strict `cache_read <= input` invariant).
    let input_tokens = raw_input.max(raw_cached_read);
    let cache_read_tokens = raw_cached_read.min(input_tokens);

    // Include `thoughtTokens` in `output_tokens` only when `raw_output` does
    // not already account for them against `totalTokens`.
    let output_tokens = match total_tokens {
        Some(total) if thought_tokens > 0 && raw_input.saturating_add(raw_output) == total => {
            raw_output
        }
        _ => raw_output.saturating_add(thought_tokens),
    };

    let model_id = usage
        .get("modelId")
        .or_else(|| usage.get("model"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let provider_id = usage
        .get("providerId")
        .or_else(|| usage.get("provider"))
        .and_then(Value::as_str)
        .map(str::to_owned);

    let report = TurnSpendReport {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        cost_micros: None,
        model_id,
        provider_id,
    }
    .with_cost_usd(cost_usd)
    .sanitized();

    let has_any = report.input_tokens > 0
        || report.output_tokens > 0
        || report.cache_read_tokens > 0
        || report.cache_write_tokens > 0
        || report.cost_micros.is_some();
    has_any.then_some(report)
}

/// Classifies JSON-RPC prompt errors carrying HTTP 429, `RESOURCE_EXHAUSTED`,
/// `quota_exceeded`, `rate_limit`, or `usage_limit` (parsing optional ISO-8601
/// or Unix `resetAt` / `retryAfter` from `error.data`).
pub(crate) fn classify_usage_limit(error: &Map<String, Value>) -> Option<UsageLimitClassification> {
    let data = error.get("data");
    let data_obj = data.and_then(Value::as_object);
    let http_status = data_obj
        .and_then(|d| {
            d.get("httpStatus")
                .or_else(|| d.get("http_status"))
                .or_else(|| d.get("statusCode"))
                .or_else(|| d.get("status"))
                .and_then(Value::as_u64)
        })
        .or_else(|| {
            error
                .get("code")
                .and_then(Value::as_i64)
                .filter(|code| *code == 429)
                .map(|_| 429)
        });

    let raw_message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut signals = vec![raw_message];
    if let Some(d) = data_obj {
        for key in [
            "errorKind",
            "error_kind",
            "code",
            "status",
            "reason",
            "type",
            "message",
            "detail",
        ] {
            if let Some(text) = d.get(key).and_then(Value::as_str) {
                signals.push(text);
            }
        }
    } else if let Some(text) = data.and_then(Value::as_str) {
        signals.push(text);
    }

    let is_limit = http_status == Some(429) || signals.iter().any(|s| matches_usage_limit_token(s));
    if !is_limit {
        return None;
    }

    let resets_at_ms = data_obj.and_then(parse_reset_timestamp_ms);
    let resets_at_secs = resets_at_ms.map(|ms| ms / 1_000).filter(|secs| *secs > 0);
    let message = sanitize_limit_message(raw_message, 8_192);
    Some(UsageLimitClassification {
        message,
        resets_at_secs,
        resets_at_ms,
    })
}

pub(crate) fn build_usage_limit_notice(
    agent_label: &str,
    classification: &UsageLimitClassification,
) -> Option<SessionNotice> {
    let provider = RequiredText::new("usageProvider", agent_label).ok()?;
    let identity = RequiredText::new("noticeIdentity", "usage-limit:standard-acp").ok()?;
    let clipped = sanitize_limit_message(
        classification.message.as_str(),
        sage_acp_protocol::intent::session_event::SESSION_NOTICE_TEXT_BYTES,
    );
    let text = RequiredText::new("noticeText", clipped).ok()?;
    let source = RequiredText::new("noticeSource", agent_label.to_ascii_lowercase()).ok()?;
    Some(SessionNotice {
        identity: Some(identity),
        level: SessionNoticeLevel::Error,
        diagnostic: false,
        text,
        source: Some(source),
        usage_limit: Some(UsageLimitNotice {
            provider,
            label: None,
            used_percent: Some(100),
            window_minutes: None,
            resets_at: classification.resets_at_secs,
        }),
    })
}

fn sanitize_limit_message(raw: &str, max_bytes: usize) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Usage limit reached".to_owned();
    }
    let pre_clipped = clip_utf8(trimmed, max_bytes);
    let redacted =
        crate::acp::redaction::text::redact_reply("usageLimitMessage", pre_clipped, max_bytes)
            .unwrap_or_else(|_| crate::acp::redaction::sanitize_diagnostic_text(pre_clipped));
    let cleaned: String = redacted
        .chars()
        .map(|ch| {
            if sage_acp_protocol::contract::has_unsafe_display_character(ch) {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let final_text = clip_utf8(cleaned.trim(), max_bytes).trim();
    if final_text.is_empty() {
        "Usage limit reached".to_owned()
    } else {
        final_text.to_owned()
    }
}

fn clip_utf8(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn matches_usage_limit_token(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("resource_exhausted")
        || lower.contains("quota_exceeded")
        || lower.contains("quota exceeded")
        || lower.contains("rate_limit")
        || lower.contains("rate limit")
        || lower.contains("usage_limit")
        || lower.contains("usage limit")
        || lower.contains("too_many_requests")
        || lower.contains("too many requests")
        || contains_http_429(&lower)
}

fn contains_http_429(lower: &str) -> bool {
    lower
        .split(|ch: char| !ch.is_ascii_alphanumeric())
        .any(|token| token == "429")
}

fn parse_reset_timestamp_ms(data: &Map<String, Value>) -> Option<i64> {
    for key in [
        "resetAtMs",
        "resetsAtMs",
        "reset_at_ms",
        "resets_at_ms",
        "resetAt",
        "resetsAt",
        "reset_at",
        "resets_at",
    ] {
        if let Some(value) = data.get(key)
            && let Some(ms) =
                parse_epoch_or_iso_ms(value, key.ends_with("Ms") || key.ends_with("_ms"))
        {
            return Some(ms);
        }
    }
    let now_ms = sage_core::time::now_millis();
    for key in ["retryAfterMs", "retry_after_ms"] {
        if let Some(delay_ms) = data.get(key).and_then(Value::as_i64).filter(|v| *v > 0) {
            return Some(now_ms.saturating_add(delay_ms));
        }
    }
    for key in [
        "retryAfterSeconds",
        "retry_after_seconds",
        "retryAfter",
        "retry_after",
    ] {
        if let Some(value) = data.get(key) {
            if let Some(secs) = value
                .as_i64()
                .or_else(|| value.as_str().and_then(|s| s.trim().parse::<i64>().ok()))
                .filter(|v| *v > 0)
            {
                return Some(now_ms.saturating_add(secs.saturating_mul(1_000)));
            }
            if let Some(text) = value.as_str()
                && let Some(secs) = parse_rfc3339_seconds(text).filter(|s| *s > 0)
            {
                return Some(secs.saturating_mul(1_000));
            }
        }
    }
    None
}

fn parse_epoch_or_iso_ms(value: &Value, explicit_ms: bool) -> Option<i64> {
    if let Some(num) = value.as_i64() {
        if num <= 0 {
            return None;
        }
        return Some(if explicit_ms || num >= 10_000_000_000 {
            num
        } else {
            num.saturating_mul(1_000)
        });
    }
    let text = value.as_str()?.trim();
    if let Ok(num) = text.parse::<i64>() {
        if num <= 0 {
            return None;
        }
        return Some(if explicit_ms || num >= 10_000_000_000 {
            num
        } else {
            num.saturating_mul(1_000)
        });
    }
    let secs = parse_rfc3339_seconds(text).filter(|s| *s > 0)?;
    Some(secs.saturating_mul(1_000))
}

fn u64_field(map: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
    keys.iter()
        .find_map(|key| map.get(*key).and_then(Value::as_u64))
}
