use std::{ffi::OsString, sync::Mutex, time::Duration};

use serde_json::Value;

use sage_acp_core::{MessageFields, ProbeCache, ReleaseVersion, known_or_probe};
use sage_acp_protocol::usage::{MAX_USAGE_WINDOWS, UsageProbeOutcome, UsageSnapshot};

use super::{
    AdmittedStandardAcpBinding,
    antigravity_probe::{
        MAX_CACHED_BINDINGS, ProbeOutput, binding_environment, run_probe_command,
        run_probe_with_stderr,
    },
    runtime::parse_rfc3339_seconds,
};

const USAGE_PROBE_TIMEOUT: Duration = Duration::from_secs(18);
/// Minimum 15-minute cache TTL for Antigravity usage & credits so repeated triggers never
/// churn `agy` / its 15-minute background updater (`W4`).
pub const USAGE_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
pub const CREDITS_CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const FAILURE_RETRY_AFTER: Duration = Duration::from_secs(5 * 60);

static PROBED_USAGE: ProbeCache<UsageProbeOutcome> = ProbeCache::new(MAX_CACHED_BINDINGS);
static PROBED_CREDITS: ProbeCache<Option<f64>> = ProbeCache::new(MAX_CACHED_BINDINGS);
static PROBING_USAGE: Mutex<()> = Mutex::new(());

pub(super) fn invalidate_usage_cache(digest: [u8; 32]) {
    PROBED_USAGE.forget(digest);
    PROBED_CREDITS.forget(digest);
}

pub(crate) fn known_usage(binding: &AdmittedStandardAcpBinding) -> Option<UsageSnapshot> {
    PROBED_USAGE.read(binding.binding_digest(), |outcome, age| match outcome {
        UsageProbeOutcome::Limits(snapshot) if age < USAGE_CACHE_TTL => Some(snapshot.clone()),
        _ => None,
    })
}

pub(crate) fn usage_outcome(binding: &AdmittedStandardAcpBinding) -> UsageProbeOutcome {
    let known = || {
        PROBED_USAGE.read(binding.binding_digest(), |outcome, age| {
            let kept = match outcome {
                UsageProbeOutcome::Limits(_) => USAGE_CACHE_TTL,
                _ => FAILURE_RETRY_AFTER,
            };
            (age < kept).then(|| outcome.clone())
        })
    };
    known_or_probe(&PROBING_USAGE, known, || probe_usage(binding))
}

fn probe_usage(binding: &AdmittedStandardAcpBinding) -> UsageProbeOutcome {
    if binding.revalidate().is_err() {
        return UsageProbeOutcome::TransientFailure;
    }
    let digest = binding.binding_digest();
    let environment = binding_environment(binding);
    let usage_args = usage_probe_args(binding.harness_version());
    let outcome = match run_probe_with_stderr(
        &binding.candidate().runtime.path,
        &usage_args,
        &environment,
        USAGE_PROBE_TIMEOUT,
    ) {
        ProbeOutput::Success(bytes) => match parse_usage_output(&bytes) {
            Some(mut snapshot) => {
                if let Some(credits) = resolve_credits(binding, digest, &bytes, &environment) {
                    snapshot.set_remaining_credits(Some(credits));
                }
                UsageProbeOutcome::Limits(snapshot)
            }
            None if looks_signed_out(&bytes) => UsageProbeOutcome::Unavailable,
            None => UsageProbeOutcome::TransientFailure,
        },
        ProbeOutput::NonZero { stdout, stderr } | ProbeOutput::TimedOut { stdout, stderr } => {
            if looks_signed_out(&stderr) || looks_signed_out(&stdout) {
                UsageProbeOutcome::Unavailable
            } else {
                UsageProbeOutcome::TransientFailure
            }
        }
        ProbeOutput::Failed => UsageProbeOutcome::TransientFailure,
    };
    PROBED_USAGE.store(digest, outcome.clone());
    outcome
}

fn resolve_credits(
    binding: &AdmittedStandardAcpBinding,
    digest: [u8; 32],
    usage_bytes: &[u8],
    environment: &[(OsString, OsString)],
) -> Option<f64> {
    if let Some(inline) = parse_credits_output(usage_bytes) {
        return Some(inline);
    }
    let known = PROBED_CREDITS.read(digest, |credits, age| {
        (age < CREDITS_CACHE_TTL).then_some(*credits)
    });
    if let Some(credits) = known {
        return credits;
    }
    let credits_args = [
        OsString::from("-p"),
        OsString::from("/credits"),
        OsString::from("--output-format"),
        OsString::from("json"),
    ];
    let credits = run_probe_command(
        &binding.candidate().runtime.path,
        &credits_args,
        environment,
        USAGE_PROBE_TIMEOUT,
    )
    .flatten()
    .and_then(|bytes| parse_credits_output(&bytes));
    PROBED_CREDITS.store(digest, credits);
    credits
}

fn usage_probe_args(version: &str) -> Vec<OsString> {
    let supports_usage_subcommand = ReleaseVersion::parse(version)
        .zip(ReleaseVersion::parse("1.5.22"))
        .is_none_or(|(cur, min)| cur >= min);
    if supports_usage_subcommand {
        vec![OsString::from("usage"), OsString::from("--json")]
    } else {
        vec![
            OsString::from("-p"),
            OsString::from("/usage"),
            OsString::from("--output-format"),
            OsString::from("json"),
        ]
    }
}

fn looks_signed_out(bytes: &[u8]) -> bool {
    let lower = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    lower.contains("please sign in")
        || lower.contains("not signed in")
        || lower.contains("unauthenticated")
        || lower.contains("login required")
        || lower.contains("authentication required. please visit")
        || lower.contains("error: authentication required")
}

fn unspent_reply(bytes: &[u8]) -> Option<Value> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    let turns = root.number("num_turns");
    (turns.unwrap_or(0) == 0).then_some(root)
}

fn reply_data(root: &Value) -> Option<&serde_json::Map<String, Value>> {
    root.pointer("/command/data")
        .or_else(|| root.get("data"))
        .unwrap_or(root)
        .as_object()
}

pub(crate) fn parse_usage_output(bytes: &[u8]) -> Option<UsageSnapshot> {
    let root = unspent_reply(bytes)?;
    let data = reply_data(&root)?;
    let groups = data.list("groups")?;

    let mut snapshot = UsageSnapshot::default();

    for group in groups {
        if snapshot.windows.len() >= MAX_USAGE_WINDOWS {
            break;
        }
        let group_name = group.text("name").unwrap_or_default();
        let group_prefix = short_group_label(group_name);
        let Some(buckets) = group.list("buckets") else {
            continue;
        };
        for bucket in buckets {
            if snapshot.windows.len() >= MAX_USAGE_WINDOWS {
                break;
            }
            let resets_at = bucket
                .get("reset_time")
                .or_else(|| bucket.get("resetTime"))
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_seconds)
                .filter(|unix_secs| *unix_secs > 0);
            // Per agy 1.5.28/1.5.29 changelog, an omitted `remaining_fraction` indicates
            // unavailable quota metadata rather than 100% exhaustion; skip it safely.
            let Some(remaining_fraction) = bucket
                .get("remaining_fraction")
                .or_else(|| bucket.get("remainingFraction"))
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite())
            else {
                continue;
            };
            let window_raw = bucket
                .text("window")
                .or_else(|| bucket.text("name"))
                .unwrap_or_default();
            let Some((window_label, window_minutes)) = parse_window_kind(window_raw) else {
                continue;
            };
            let label = if group_prefix.is_empty() {
                window_label.to_owned()
            } else if window_label == "5h" {
                format!("5h · {group_prefix}")
            } else {
                format!("{group_prefix} {window_label}")
            };
            let clamped = remaining_fraction.clamp(0.0, 1.0);
            let used_percent = ((1.0 - clamped) * 100.0).round() as i64;
            if clamped <= 0.0 {
                snapshot.limit_reached = true;
            }
            snapshot.push(Some(&label), used_percent, Some(window_minutes), resets_at);
        }
    }

    (!snapshot.windows.is_empty()).then_some(snapshot)
}

pub(crate) fn parse_credits_output(bytes: &[u8]) -> Option<f64> {
    let root = unspent_reply(bytes)?;
    let data = reply_data(&root)?;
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
    if lower.contains("neon") {
        return "Neon".to_owned();
    }
    if lower.contains("gemini") && lower.contains("pro") {
        return "Pro".to_owned();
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

#[cfg(test)]
mod tests {
    use super::{parse_credits_output, parse_usage_output};

    #[test]
    fn parses_agy_usage_command_envelope_skips_missing_fraction_and_reads_credits() {
        let usage = br#"{"num_turns": 0, "command": {"data": {"groups": [
            {"name": "Gemini Models", "buckets": [
                {"window": "5h", "remaining_fraction": 0.72, "reset_time": "2026-12-12T20:00:00Z"},
                {"window": "weekly", "remaining_fraction": 0.5}
            ]},
            {"name": "Claude and GPT models", "buckets": [
                {"window": "5h", "reset_time": "2026-12-12T21:00:00Z"},
                {"window": "weekly", "remaining_fraction": 0.0}
            ]}
        ]}}}"#;
        let snap = parse_usage_output(usage).expect("usage envelope");
        assert!(snap.limit_reached);
        let windows: Vec<_> = snap
            .windows
            .iter()
            .map(|window| (window.label.as_deref().unwrap(), window.used_percent))
            .collect();
        assert_eq!(
            windows,
            [
                ("5h · Gemini", 28),
                ("Gemini Weekly", 50),
                ("Claude/GPT Weekly", 100)
            ]
        );

        let credits_payload =
            br#"{"num_turns": 0, "command": {"data": {"remaining_credits": 42.5}}}"#;
        assert_eq!(parse_credits_output(credits_payload), Some(42.5));

        assert!(super::looks_signed_out(b"Error: authentication required"));
        assert!(!super::looks_signed_out(b"transient 503 error"));
    }
}
