use std::{sync::Mutex, time::Duration};

use serde_json::Value;

use sage_acp_core::{MessageFields, ProbeCache, ReleaseVersion, known_or_probe};
use sage_acp_protocol::usage::{MAX_USAGE_WINDOWS, UsageProbeOutcome, UsageSnapshot};

use super::{
    AdmittedStandardAcpBinding,
    antigravity_probe::{MAX_CACHED_BINDINGS, ProbeOutput, run_probe},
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
    let refused = |outputs: &[&[u8]]| {
        if outputs.iter().any(|output| looks_signed_out(output)) {
            UsageProbeOutcome::Unavailable
        } else {
            UsageProbeOutcome::TransientFailure
        }
    };
    let args = usage_probe_args(binding.harness_version());
    let outcome = match run_probe(binding, args, USAGE_PROBE_TIMEOUT) {
        ProbeOutput::Success(bytes) => match parse_usage_output(&bytes) {
            Some(mut snapshot) => {
                if let Some(credits) = resolve_credits(binding, &bytes) {
                    snapshot.set_remaining_credits(Some(credits));
                }
                UsageProbeOutcome::Limits(snapshot)
            }
            None => refused(&[&bytes]),
        },
        ProbeOutput::Unsuccessful { stdout, stderr } => refused(&[&stderr, &stdout]),
        ProbeOutput::Failed => UsageProbeOutcome::TransientFailure,
    };
    PROBED_USAGE.store(binding.binding_digest(), outcome.clone());
    outcome
}

fn resolve_credits(binding: &AdmittedStandardAcpBinding, usage_bytes: &[u8]) -> Option<f64> {
    if let Some(inline) = parse_credits_output(usage_bytes) {
        return Some(inline);
    }
    let digest = binding.binding_digest();
    let known = PROBED_CREDITS.read(digest, |credits, age| {
        (age < CREDITS_CACHE_TTL).then_some(*credits)
    });
    known.unwrap_or_else(|| {
        let args = ["-p", "/credits", "--output-format", "json"];
        let credits = run_probe(binding, &args, USAGE_PROBE_TIMEOUT)
            .success()
            .and_then(|bytes| parse_credits_output(&bytes));
        PROBED_CREDITS.store(digest, credits);
        credits
    })
}

fn usage_probe_args(version: &str) -> &'static [&'static str] {
    let before_usage_subcommand = ReleaseVersion::parse(version)
        .zip(ReleaseVersion::parse("1.5.22"))
        .is_some_and(|(current, first)| current < first);
    if before_usage_subcommand {
        &["-p", "/usage", "--output-format", "json"]
    } else {
        &["usage", "--json"]
    }
}

fn looks_signed_out(bytes: &[u8]) -> bool {
    let lower = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    [
        "please sign in",
        "not signed in",
        "unauthenticated",
        "login required",
        "authentication required. please visit",
        "error: authentication required",
    ]
    .iter()
    .any(|hint| lower.contains(hint))
}

fn unspent_data(bytes: &[u8]) -> Option<Value> {
    let root: Value = serde_json::from_slice(bytes).ok()?;
    let data = root
        .pointer("/command/data")
        .or_else(|| root.get("data"))
        .unwrap_or(&root);
    (root.number("num_turns").unwrap_or(0) == 0).then(|| data.clone())
}

fn stated<'a>(fields: &'a Value, names: [&str; 2]) -> Option<&'a Value> {
    names.iter().find_map(|name| fields.get(name))
}

pub(crate) fn parse_usage_output(bytes: &[u8]) -> Option<UsageSnapshot> {
    let data = unspent_data(bytes)?;
    let mut snapshot = UsageSnapshot::default();
    let buckets = data.list("groups")?.iter().flat_map(|group| {
        let name = group.text("name").unwrap_or_default();
        let buckets = group.list("buckets").into_iter().flatten();
        buckets.map(move |bucket| (name, bucket))
    });
    for (group, bucket) in buckets {
        if snapshot.windows.len() >= MAX_USAGE_WINDOWS {
            break;
        }
        let resets_at = stated(bucket, ["reset_time", "resetTime"])
            .and_then(Value::as_str)
            .and_then(parse_rfc3339_seconds)
            .filter(|unix_secs| *unix_secs > 0);
        // Per agy 1.5.28/1.5.29 changelog, an omitted `remaining_fraction` indicates
        // unavailable quota metadata rather than 100% exhaustion; skip it safely.
        let Some(remaining) = stated(bucket, ["remaining_fraction", "remainingFraction"])
            .and_then(Value::as_f64)
            .filter(|fraction| fraction.is_finite())
            .map(|fraction| fraction.clamp(0.0, 1.0))
        else {
            continue;
        };
        let window = bucket.text("window").or_else(|| bucket.text("name"));
        let Some((window, minutes)) = window.and_then(parse_window_kind) else {
            continue;
        };
        let label = match (short_group_label(group), window) {
            ("", window) => window.to_owned(),
            (group, "5h") => format!("5h · {group}"),
            (group, window) => format!("{group} {window}"),
        };
        snapshot.limit_reached |= remaining <= 0.0;
        let used_percent = ((1.0 - remaining) * 100.0).round() as i64;
        snapshot.push(Some(&label), used_percent, Some(minutes), resets_at);
    }
    (!snapshot.windows.is_empty()).then_some(snapshot)
}

pub(crate) fn parse_credits_output(bytes: &[u8]) -> Option<f64> {
    stated(
        &unspent_data(bytes)?,
        ["remaining_credits", "remainingCredits"],
    )
    .and_then(Value::as_f64)
    .filter(|value| value.is_finite() && *value >= 0.0)
}

fn short_group_label(raw: &str) -> &str {
    let name = raw.trim();
    let lower = name.to_ascii_lowercase();
    let names = |word| lower.contains(word);
    if names("claude") && names("gpt") {
        "Claude/GPT"
    } else if names("neon") {
        "Neon"
    } else if names("gemini") && names("pro") {
        "Pro"
    } else if lower.starts_with("gemini") {
        "Gemini"
    } else {
        [" Models", " models", " Model", " model"]
            .iter()
            .find_map(|suffix| name.strip_suffix(suffix))
            .map_or(name, str::trim)
    }
}

fn parse_window_kind(raw: &str) -> Option<(&'static str, i64)> {
    let lower = raw.trim().to_ascii_lowercase();
    let names = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    if lower == "5h" || names(&["five hour", "5-hour", "5 hour"]) {
        Some(("5h", 300))
    } else if lower == "7d" || names(&["weekly", "7 day"]) {
        Some(("Weekly", 10_080))
    } else if lower == "24h" || names(&["daily"]) {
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
