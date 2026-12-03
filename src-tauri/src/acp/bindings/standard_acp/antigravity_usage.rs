//! Pure JSON parsers for Antigravity read-only CLI quota & credits probes
//! (`agy -p "/usage" --output-format json` and
//! `agy -p "/credits" --output-format json`).

use serde_json::Value;

use sage_acp_protocol::usage::{MAX_USAGE_WINDOWS, UsageSnapshot};

use super::runtime::parse_rfc3339_seconds;

/// Parses `agy -p "/usage" --output-format json` stdout into a bounded
/// [`UsageSnapshot`]. Enforces:
/// - `num_turns == 0` (rejects any response that consumed an LLM turn);
/// - `plan = None` (`command.data.description` is a quota explanation, never a tier name);
/// - epoch-0 reset sentinel (`"1970-01-01T00:00:00Z"` -> `resets_at: None`);
/// - group-disambiguated bucket labels (`"Gemini 5h"`, `"Gemini Weekly"`,
///   `"Claude/GPT 5h"`, `"Claude/GPT Weekly"`).
pub(crate) fn parse_usage_output(bytes: &[u8]) -> Option<UsageSnapshot> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    if root
        .get("num_turns")
        .and_then(Value::as_u64)
        .is_some_and(|turns| turns > 0)
    {
        return None;
    }
    let data = root
        .pointer("/command/data")
        .or_else(|| root.get("data"))
        .and_then(Value::as_object)?;
    let groups = data.get("groups").and_then(Value::as_array)?;

    let mut snapshot = UsageSnapshot {
        plan: None,
        ..UsageSnapshot::default()
    };

    for group in groups {
        if snapshot.windows.len() >= MAX_USAGE_WINDOWS {
            break;
        }
        let group_name = group
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let group_prefix = short_group_label(group_name);
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        for bucket in buckets {
            if snapshot.windows.len() >= MAX_USAGE_WINDOWS {
                break;
            }
            let Some(remaining_fraction) = bucket
                .get("remaining_fraction")
                .or_else(|| bucket.get("remainingFraction"))
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
            else {
                continue;
            };
            let window_raw = bucket
                .get("window")
                .and_then(Value::as_str)
                .or_else(|| bucket.get("name").and_then(Value::as_str))
                .unwrap_or_default();
            let Some((window_label, window_minutes)) = parse_window_kind(window_raw) else {
                continue;
            };
            let label = if group_prefix.is_empty() {
                window_label.to_owned()
            } else {
                format!("{group_prefix} {window_label}")
            };
            let clamped = remaining_fraction.clamp(0.0, 1.0);
            let used_percent = ((1.0 - clamped) * 100.0).round() as i64;
            if clamped <= 0.0 {
                snapshot.limit_reached = true;
            }
            let resets_at = bucket
                .get("reset_time")
                .or_else(|| bucket.get("resetTime"))
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_seconds)
                .filter(|unix_secs| *unix_secs > 0);
            snapshot.push(Some(&label), used_percent, Some(window_minutes), resets_at);
        }
    }

    (!snapshot.windows.is_empty()).then_some(snapshot)
}

/// Parses `agy -p "/credits" --output-format json` stdout into optional
/// `remaining_credits`. Rejects responses with `num_turns > 0` or negative/NaN values.
pub(crate) fn parse_credits_output(bytes: &[u8]) -> Option<f64> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    if root
        .get("num_turns")
        .and_then(Value::as_u64)
        .is_some_and(|turns| turns > 0)
    {
        return None;
    }
    let data = root
        .pointer("/command/data")
        .or_else(|| root.get("data"))
        .and_then(Value::as_object)?;
    data.get("remaining_credits")
        .or_else(|| data.get("remainingCredits"))
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite() && *value >= 0.0)
}

fn short_group_label(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("claude") && lower.contains("gpt") {
        return "Claude/GPT".to_owned();
    }
    if lower.starts_with("gemini") {
        return "Gemini".to_owned();
    }
    for suffix in [" Models", " models", " Model", " model"] {
        if let Some(stripped) = trimmed.strip_suffix(suffix) {
            return stripped.trim().to_owned();
        }
    }
    trimmed.to_owned()
}

fn parse_window_kind(raw: &str) -> Option<(&'static str, i64)> {
    let lower = raw.trim().to_ascii_lowercase();
    if lower == "5h"
        || lower.contains("five hour")
        || lower.contains("5-hour")
        || lower.contains("5 hour")
    {
        Some(("5h", 300))
    } else if lower == "weekly"
        || lower == "7d"
        || lower.contains("weekly")
        || lower.contains("7 day")
    {
        Some(("Weekly", 10_080))
    } else if lower == "daily" || lower == "24h" || lower.contains("daily") {
        Some(("Daily", 1_440))
    } else {
        None
    }
}
