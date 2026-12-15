use std::{
    ffi::OsString,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde_json::Value;

use sage_acp_core::{ReleaseVersion, cache_entry, lock};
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

enum ProbedUsage {
    Usage(UsageSnapshot, Instant),
    Unavailable(Instant),
    Failed(Instant),
}

static PROBED_USAGE: Mutex<Vec<([u8; 32], ProbedUsage)>> = Mutex::new(Vec::new());
type CachedCreditEntry = ([u8; 32], Option<f64>, Instant);
static PROBED_CREDITS: Mutex<Vec<CachedCreditEntry>> = Mutex::new(Vec::new());
static PROBING_USAGE: Mutex<()> = Mutex::new(());

pub(super) fn invalidate_usage_cache(digest: [u8; 32]) {
    lock(&PROBED_USAGE).retain(|(key, _)| *key != digest);
    lock(&PROBED_CREDITS).retain(|(key, _, _)| *key != digest);
}

pub(crate) fn known_usage(binding: &AdmittedStandardAcpBinding) -> Option<UsageSnapshot> {
    let digest = binding.binding_digest();
    match lock(&PROBED_USAGE).iter().find(|(key, _)| *key == digest) {
        Some((_, ProbedUsage::Usage(snapshot, at))) if at.elapsed() < USAGE_CACHE_TTL => {
            Some(snapshot.clone())
        }
        _ => None,
    }
}

pub(crate) fn usage(binding: &AdmittedStandardAcpBinding) -> Option<UsageSnapshot> {
    match usage_outcome(binding) {
        UsageProbeOutcome::Limits(snapshot) => Some(snapshot),
        UsageProbeOutcome::Unavailable | UsageProbeOutcome::TransientFailure => None,
    }
}

pub(crate) fn usage_outcome(binding: &AdmittedStandardAcpBinding) -> UsageProbeOutcome {
    let digest = binding.binding_digest();
    let ready = || match lock(&PROBED_USAGE).iter().find(|(key, _)| *key == digest) {
        Some((_, ProbedUsage::Usage(snapshot, at))) if at.elapsed() < USAGE_CACHE_TTL => {
            Some(UsageProbeOutcome::Limits(snapshot.clone()))
        }
        Some((_, ProbedUsage::Unavailable(at))) if at.elapsed() < FAILURE_RETRY_AFTER => {
            Some(UsageProbeOutcome::Unavailable)
        }
        Some((_, ProbedUsage::Failed(at))) if at.elapsed() < FAILURE_RETRY_AFTER => {
            Some(UsageProbeOutcome::TransientFailure)
        }
        _ => None,
    };
    if let Some(known) = ready() {
        return known;
    }
    let _probing = lock(&PROBING_USAGE);
    if let Some(known) = ready() {
        return known;
    }
    if binding.revalidate().is_err() {
        return UsageProbeOutcome::TransientFailure;
    }
    let Some(environment) = binding_environment(binding) else {
        return UsageProbeOutcome::TransientFailure;
    };
    let usage_args = usage_probe_args(binding.harness_version());
    let outcome = match run_probe_with_stderr(
        &binding.candidate().runtime.path,
        &usage_args,
        &environment,
        USAGE_PROBE_TIMEOUT,
    ) {
        ProbeOutput::Success(bytes) => match parse_usage_output(&bytes) {
            Some(mut snapshot) => {
                if let Some(credits) = resolve_credits(binding, &digest, &bytes, &environment) {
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
    let now = Instant::now();
    let cached = match &outcome {
        UsageProbeOutcome::Limits(snapshot) => ProbedUsage::Usage(snapshot.clone(), now),
        UsageProbeOutcome::Unavailable => ProbedUsage::Unavailable(now),
        UsageProbeOutcome::TransientFailure => ProbedUsage::Failed(now),
    };
    cache_entry(&PROBED_USAGE, MAX_CACHED_BINDINGS, digest, cached);
    outcome
}

fn resolve_credits(
    binding: &AdmittedStandardAcpBinding,
    digest: &[u8; 32],
    usage_bytes: &[u8],
    environment: &[(OsString, OsString)],
) -> Option<f64> {
    if let Some(inline) = parse_credits_output(usage_bytes) {
        return Some(inline);
    }
    if let Some((_, credits, at)) = lock(&PROBED_CREDITS)
        .iter()
        .find(|(key, _, _)| key == digest)
        && at.elapsed() < CREDITS_CACHE_TTL
    {
        return *credits;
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
    let mut cache = lock(&PROBED_CREDITS);
    cache.retain(|(key, _, _)| key != digest);
    if cache.len() >= MAX_CACHED_BINDINGS {
        cache.remove(0);
    }
    cache.push((*digest, credits, Instant::now()));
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
        .unwrap_or(&root)
        .as_object()?;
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
                .get("window")
                .and_then(Value::as_str)
                .or_else(|| bucket.get("name").and_then(Value::as_str))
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
        .unwrap_or(&root)
        .as_object()?;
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
        let usage_payload = br#"{
            "num_turns": 0,
            "command": {
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                { "window": "5h", "remaining_fraction": 0.72, "reset_time": "2026-12-12T20:00:00Z" },
                                { "window": "weekly", "remaining_fraction": 0.5, "reset_time": "2026-12-19T00:00:00Z" }
                            ]
                        },
                        {
                            "name": "Claude and GPT models",
                            "buckets": [
                                { "window": "5h", "reset_time": "2026-12-12T21:00:00Z" },
                                { "window": "weekly", "remaining_fraction": 0.0, "reset_time": "2026-12-19T00:00:00Z" }
                            ]
                        }
                    ]
                }
            }
        }"#;
        let snap = parse_usage_output(usage_payload).expect("parse agy usage command envelope");
        assert!(snap.limit_reached);
        assert_eq!(snap.windows.len(), 3, "missing remaining_fraction skipped");
        assert_eq!(snap.windows[0].label.as_deref(), Some("5h · Gemini"));
        assert_eq!(snap.windows[0].used_percent, 28);
        assert_eq!(snap.windows[1].label.as_deref(), Some("Gemini Weekly"));
        assert_eq!(snap.windows[1].used_percent, 50);
        assert_eq!(snap.windows[2].label.as_deref(), Some("Claude/GPT Weekly"));
        assert_eq!(snap.windows[2].used_percent, 100);

        let credits_payload =
            br#"{"num_turns": 0, "command": {"data": {"remaining_credits": 42.5}}}"#;
        assert_eq!(parse_credits_output(credits_payload), Some(42.5));

        assert_eq!(
            super::usage_probe_args("1.5.22"),
            vec![
                std::ffi::OsString::from("usage"),
                std::ffi::OsString::from("--json")
            ]
        );
        assert_eq!(
            super::usage_probe_args("1.5.19")[0],
            std::ffi::OsString::from("-p")
        );
        for msg in [
            "Please sign in to view account usage",
            "Authentication required. Please visit https://example.com",
            "Error: authentication required",
        ] {
            assert!(super::looks_signed_out(msg.as_bytes()), "missed: {msg}");
        }
        assert!(!super::looks_signed_out(b"transient 503 error"));
    }
}
