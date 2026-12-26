use sage_acp_core::{MessageFields, redact_reply, sanitize_diagnostic_text};
use serde_json::Value;

use sage_acp_protocol::{
    contract::{RequiredText, has_unsafe_display_character},
    intent::session_event::{SessionNotice, SessionNoticeLevel, UsageLimitNotice},
    usage::TurnSpendReport,
};

use sage_core::text::clip_utf8;

use super::Fields;
use super::decode::{filled, first_field};
use crate::runtime::parse_rfc3339_seconds;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageLimitClassification {
    pub message: String,
    pub resets_at_secs: Option<i64>,
    pub resets_at_ms: Option<i64>,
}

pub(crate) fn extract_turn_spend(result: &Value) -> Option<TurnSpendReport> {
    let usage = result.object("usage")?;
    let tokens = |keys: &[&str]| keys.iter().find_map(|key| usage.number(key));
    let raw_input = tokens(&["inputTokens", "input_tokens"]).unwrap_or(0);
    let raw_output = tokens(&["outputTokens", "output_tokens"]).unwrap_or(0);
    let cached = tokens(&["cachedReadTokens", "cacheReadTokens", "cache_read_tokens"]);
    let written = tokens(&[
        "cachedWriteTokens",
        "cacheWriteTokens",
        "cache_write_tokens",
    ]);
    let thought = tokens(&["thoughtTokens", "thought_tokens"]).unwrap_or(0);
    let total = tokens(&["totalTokens", "total_tokens"]);
    let includes_thought = thought > 0 && Some(raw_input.saturating_add(raw_output)) == total;
    let cost = first_field(usage, &["costUsd", "cost_usd"]).and_then(Value::as_f64);
    let name = |keys: &[&str]| Some(first_field(usage, keys)?.as_str()?.to_owned());

    let cache_read_tokens = cached.unwrap_or(0);
    let report = TurnSpendReport {
        input_tokens: raw_input.max(cache_read_tokens),
        output_tokens: if includes_thought {
            raw_output
        } else {
            raw_output.saturating_add(thought)
        },
        cache_read_tokens,
        cache_write_tokens: written.unwrap_or(0),
        cost_micros: None,
        model_id: name(&["modelId", "model"]),
        provider_id: name(&["providerId", "provider"]),
    }
    .with_cost_usd(cost)
    .sanitized();

    let has_any = report.input_tokens > 0
        || report.output_tokens > 0
        || report.cache_write_tokens > 0
        || report.cost_micros.is_some();
    has_any.then_some(report)
}

pub(crate) fn classify_usage_limit(error: &Fields) -> Option<UsageLimitClassification> {
    let data = error.get("data");
    let details = data.and_then(Value::as_object);
    let statuses = ["httpStatus", "http_status", "statusCode", "status"];
    let http_status = details
        .and_then(|details| first_field(details, &statuses)?.as_u64())
        .or_else(|| error.number("code"));

    let raw_message = error.text("message").unwrap_or_default();
    let detail_keys = [
        "errorKind",
        "error_kind",
        "code",
        "status",
        "reason",
        "type",
        "message",
        "detail",
    ];
    let stated = detail_keys.iter().filter_map(|key| details?.text(key));
    let mut signals = [raw_message]
        .into_iter()
        .chain(data.and_then(Value::as_str))
        .chain(stated);
    if http_status != Some(429) && !signals.any(matches_usage_limit_token) {
        return None;
    }

    let resets_at_ms = details.and_then(parse_reset_timestamp_ms);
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
    let clipped = clip_utf8(raw.trim(), max_bytes);
    let redacted = redact_reply("usageLimitMessage", clipped, max_bytes)
        .unwrap_or_else(|_| sanitize_diagnostic_text(clipped));
    let shown = redacted.replace(has_unsafe_display_character, " ");
    filled(clip_utf8(shown.trim(), max_bytes))
        .unwrap_or("Usage limit reached")
        .to_owned()
}

fn matches_usage_limit_token(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let phrases = [
        "resource_exhausted",
        "quota_exceeded",
        "quota exceeded",
        "rate_limit",
        "rate limit",
        "usage_limit",
        "usage limit",
        "too_many_requests",
        "too many requests",
    ];
    phrases.iter().any(|phrase| lower.contains(phrase))
        || lower
            .split(|character: char| !character.is_ascii_alphanumeric())
            .any(|token| token == "429")
}

fn parse_reset_timestamp_ms(data: &Fields) -> Option<i64> {
    let resets = [
        "resetAtMs",
        "resetsAtMs",
        "reset_at_ms",
        "resets_at_ms",
        "resetAt",
        "resetsAt",
        "reset_at",
        "resets_at",
    ];
    let stated = resets.iter().find_map(|key| {
        let explicit_ms = key.ends_with("Ms") || key.ends_with("_ms");
        parse_epoch_or_iso_ms(data.get(*key)?, explicit_ms)
    });
    if stated.is_some() {
        return stated;
    }
    let now_ms = sage_core::time::now_millis();
    let delay_ms = ["retryAfterMs", "retry_after_ms"]
        .iter()
        .find_map(|key| data.get(*key)?.as_i64().filter(|delay| *delay > 0));
    if let Some(delay_ms) = delay_ms {
        return Some(now_ms.saturating_add(delay_ms));
    }
    let retries = [
        "retryAfterSeconds",
        "retry_after_seconds",
        "retryAfter",
        "retry_after",
    ];
    retries.iter().find_map(|key| {
        let value = data.get(*key)?;
        match whole_number(value).filter(|seconds| *seconds > 0) {
            Some(seconds) => Some(now_ms.saturating_add(seconds.saturating_mul(1_000))),
            None => iso_ms(value.as_str()?),
        }
    })
}

fn whole_number(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_str()?.trim().parse().ok())
}

fn iso_ms(text: &str) -> Option<i64> {
    let seconds = parse_rfc3339_seconds(text).filter(|seconds| *seconds > 0)?;
    Some(seconds.saturating_mul(1_000))
}

fn parse_epoch_or_iso_ms(value: &Value, explicit_ms: bool) -> Option<i64> {
    match whole_number(value) {
        Some(number) if number <= 0 => None,
        Some(number) if explicit_ms || number >= 10_000_000_000 => Some(number),
        Some(number) => Some(number.saturating_mul(1_000)),
        None => iso_ms(value.as_str()?.trim()),
    }
}
