use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{BridgeEvent, Inbound, SdkBridge};
use sage_acp_core::NativeRpcReply;
use sage_acp_protocol::usage::{TurnSpendReport, UsageSnapshot};

const FIVE_HOURS: i64 = 5 * 60;
const SEVEN_DAYS: i64 = 7 * 24 * 60;

const WINDOWS: [(&str, Option<&str>, i64, bool); 4] = [
    ("five_hour", None, FIVE_HOURS, true),
    ("seven_day", None, SEVEN_DAYS, true),
    ("seven_day_opus", Some("Opus"), SEVEN_DAYS, false),
    ("seven_day_sonnet", Some("Sonnet"), SEVEN_DAYS, false),
];

#[derive(Debug, Clone, PartialEq)]
pub(in crate::sdk) enum UsageReply {
    Limits(UsageSnapshot),
    Unsupported,
}

impl SdkBridge {
    pub(super) fn track_context(&mut self, usage: &Value, inbound: &mut Inbound) {
        match prompt_tokens(usage) {
            Some(0) => {}
            prompt => {
                self.context_tokens = prompt.and_then(|prompt| with_reply(usage, prompt));
                if self.context_tokens.is_none() {
                    self.report_context(0, inbound);
                }
            }
        }
    }

    pub(super) fn report_context(&self, used: u64, inbound: &mut Inbound) {
        inbound.events.push(BridgeEvent::Usage {
            used,
            size: self.context_size,
        });
    }
}

fn count(usage: &Value, key: &str) -> u64 {
    usage.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn prompt_tokens(usage: &Value) -> Option<u64> {
    [
        "input_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ]
    .into_iter()
    .try_fold(0_u64, |sum, key| sum.checked_add(count(usage, key)))
}

fn with_reply(usage: &Value, prompt: u64) -> Option<u64> {
    prompt.checked_add(count(usage, "output_tokens"))
}

pub(super) fn result_tokens(usage: &Value) -> Option<u64> {
    let prompt = prompt_tokens(usage)?;
    with_reply(usage, prompt)
}

pub(super) fn context_window(sdk: &Value) -> Option<u64> {
    sdk.get("modelUsage")?
        .as_object()?
        .values()
        .filter_map(|usage| usage.get("contextWindow").and_then(Value::as_u64))
        .max()
}

#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct SpendHighWater {
    cumulative_cost_usd: f64,
    cumulative_model_tokens: (u64, u64, u64, u64),
    has_seen_result: bool,
}

pub(super) fn turn_spend(sdk: &Value, high_water: &mut SpendHighWater) -> Option<TurnSpendReport> {
    let usage = &sdk["usage"];
    let usage_in = count(usage, "input_tokens");
    let usage_out = count(usage, "output_tokens");
    let usage_cr = count(usage, "cache_read_input_tokens");
    let usage_cw = count(usage, "cache_creation_input_tokens");
    let mut summed_cost = 0.0_f64;
    let mut has_model_cost = false;
    let mut primary_model: Option<(String, u64, f64)> = None;
    let mut model_totals: Option<(u64, u64, u64, u64)> = None;

    if let Some(models) = sdk.get("modelUsage").and_then(Value::as_object) {
        let mut model_in = 0_u64;
        let mut model_out = 0_u64;
        let mut model_cr = 0_u64;
        let mut model_cw = 0_u64;
        for (model_id, entry) in models {
            let entry_in = count(entry, "inputTokens");
            let entry_out = count(entry, "outputTokens");
            let entry_cr = count(entry, "cacheReadInputTokens");
            let entry_cw = count(entry, "cacheCreationInputTokens");
            model_in = model_in.saturating_add(entry_in);
            model_out = model_out.saturating_add(entry_out);
            model_cr = model_cr.saturating_add(entry_cr);
            model_cw = model_cw.saturating_add(entry_cw);
            let entry_cost = entry
                .get("costUSD")
                .and_then(Value::as_f64)
                .filter(|c| c.is_finite() && *c >= 0.0)
                .unwrap_or(0.0);
            if entry.get("costUSD").and_then(Value::as_f64).is_some() {
                has_model_cost = true;
                summed_cost += entry_cost;
            }
            let entry_tokens = entry_in
                .saturating_add(entry_out)
                .saturating_add(entry_cr)
                .saturating_add(entry_cw);
            let replace = match &primary_model {
                None => true,
                Some((_, best_tokens, best_cost)) => {
                    entry_cost > *best_cost
                        || (entry_cost == *best_cost && entry_tokens > *best_tokens)
                }
            };
            if replace {
                primary_model = Some((model_id.clone(), entry_tokens, entry_cost));
            }
        }
        if model_in > 0 || model_out > 0 || model_cr > 0 || model_cw > 0 {
            model_totals = Some((model_in, model_out, model_cr, model_cw));
        }
    }

    let (input_tokens, output_tokens, cache_read_tokens, cache_write_tokens) = match model_totals {
        Some((m_in, m_out, m_cr, m_cw)) => {
            let prev = high_water.cumulative_model_tokens;
            let monotonic = high_water.has_seen_result
                && m_in >= prev.0
                && m_out >= prev.1
                && m_cr >= prev.2
                && m_cw >= prev.3;
            let delta = if monotonic {
                (m_in - prev.0, m_out - prev.1, m_cr - prev.2, m_cw - prev.3)
            } else {
                (m_in, m_out, m_cr, m_cw)
            };
            high_water.cumulative_model_tokens = (m_in, m_out, m_cr, m_cw);
            if delta.0 == 0 && delta.1 == 0 && delta.2 == 0 && delta.3 == 0 {
                (usage_in, usage_out, usage_cr, usage_cw)
            } else {
                delta
            }
        }
        None => (usage_in, usage_out, usage_cr, usage_cw),
    };

    let raw_cost = sdk
        .get("total_cost_usd")
        .and_then(Value::as_f64)
        .filter(|cost| cost.is_finite() && *cost >= 0.0)
        .or_else(|| has_model_cost.then_some(summed_cost));
    let turn_cost = raw_cost.map(|cumulative| {
        let delta = if high_water.has_seen_result && cumulative >= high_water.cumulative_cost_usd {
            (cumulative - high_water.cumulative_cost_usd).max(0.0)
        } else {
            cumulative
        };
        high_water.cumulative_cost_usd = cumulative;
        delta
    });
    if raw_cost.is_some() || model_totals.is_some() {
        high_water.has_seen_result = true;
    }

    let any_tokens = input_tokens
        .saturating_add(output_tokens)
        .saturating_add(cache_read_tokens)
        .saturating_add(cache_write_tokens)
        > 0;
    if !any_tokens && !turn_cost.is_some_and(|cost| cost > 0.0) {
        return None;
    }
    Some(
        TurnSpendReport {
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            cost_micros: None,
            model_id: primary_model.map(|(model, _, _)| model),
            provider_id: Some("anthropic".to_owned()),
        }
        .with_cost_usd(turn_cost)
        .sanitized(),
    )
}

pub(in crate::sdk) fn read_request() -> Value {
    json!({"subtype": "get_usage", "skip_behaviors": true})
}

pub(in crate::sdk) fn parse_usage_probe_outcome(
    reply: &Value,
) -> sage_acp_protocol::usage::UsageProbeOutcome {
    match usage_reply(reply) {
        Some(UsageReply::Limits(snapshot)) => {
            sage_acp_protocol::usage::UsageProbeOutcome::Limits(snapshot)
        }
        Some(UsageReply::Unsupported) => sage_acp_protocol::usage::UsageProbeOutcome::Unavailable,
        None => sage_acp_protocol::usage::UsageProbeOutcome::TransientFailure,
    }
}

pub(in crate::sdk) fn parse_usage_snapshot(reply: &Value) -> Option<UsageSnapshot> {
    match usage_reply(reply)? {
        UsageReply::Limits(snapshot) => Some(snapshot),
        UsageReply::Unsupported => None,
    }
}

pub(super) fn answered(reply: Option<&Value>, inbound: &mut Inbound) {
    let usage = reply.and_then(usage_reply);
    inbound.native = Some(if usage.is_some() {
        NativeRpcReply::UsageRead
    } else {
        NativeRpcReply::Rejected
    });
    inbound.usage = usage;
}

fn usage_reply(reply: &Value) -> Option<UsageReply> {
    match reply
        .get("rate_limits_available")
        .and_then(Value::as_bool)?
    {
        false => Some(UsageReply::Unsupported),
        true => limits(reply).map(UsageReply::Limits),
    }
}

fn limits(reply: &Value) -> Option<UsageSnapshot> {
    let limits = reply.get("rate_limits")?.as_object()?;
    let mut snapshot = UsageSnapshot::default();
    if let Some(plan) = reply.get("subscription_type").and_then(Value::as_str) {
        snapshot.set_plan(plan);
    }
    let named = WINDOWS
        .iter()
        .filter_map(|&(key, label, minutes, plan_wide)| {
            Some((limits.get(key)?, label, minutes, plan_wide))
        });
    let scoped = limits
        .get("model_scoped")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|window| {
            let label = window.get("display_name")?.as_str()?;
            let listed = WINDOWS.iter().any(|&(key, known, ..)| {
                known == Some(label) && limits.get(key).is_some_and(|value| !value.is_null())
            });
            (!listed).then_some((window, Some(label), SEVEN_DAYS, false))
        });
    for (window, label, minutes, plan_wide) in named.chain(scoped) {
        let Some(used) = window.get("utilization").and_then(Value::as_f64) else {
            continue;
        };
        snapshot.limit_reached |= plan_wide && used >= 100.0;
        let resets_at = window
            .get("resets_at")
            .and_then(Value::as_str)
            .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
            .map(OffsetDateTime::unix_timestamp);
        snapshot.push(label, used.floor() as i64, Some(minutes), resets_at);
    }
    // Claude Code 2.1.346+ also emits structured `rate_limits.limits[]` entries (`session`,
    // `weekly_all`, `weekly_scoped` with `scope.model.display_name`). Fill any missing windows.
    for entry in limits
        .get("limits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(kind) = entry.get("kind").and_then(Value::as_str) else {
            continue;
        };
        let (label, minutes, plan_wide): (Option<&str>, i64, bool) = match kind {
            "session" => (None, FIVE_HOURS, true),
            "weekly_all" => (None, SEVEN_DAYS, true),
            "weekly_scoped" => {
                let Some(name) = entry
                    .pointer("/scope/model/display_name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|name| !name.is_empty())
                else {
                    continue;
                };
                (Some(name), SEVEN_DAYS, false)
            }
            _ => continue,
        };
        let already = snapshot.windows.iter().any(|w| {
            w.window_minutes == u32::try_from(minutes).ok() && w.label.as_deref() == label
        });
        if already {
            continue;
        }
        let Some(used) = entry.get("percent").and_then(Value::as_f64) else {
            continue;
        };
        snapshot.limit_reached |= plan_wide && used >= 100.0;
        let resets_at = entry
            .get("resets_at")
            .and_then(Value::as_str)
            .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
            .map(OffsetDateTime::unix_timestamp);
        snapshot.push(label, used.floor() as i64, Some(minutes), resets_at);
    }
    (!snapshot.windows.is_empty() || snapshot.limit_reached || snapshot.plan.is_some())
        .then_some(snapshot)
}

#[cfg(test)]
mod tests {
    use sage_acp_protocol::usage::UsageProbeOutcome;
    use serde_json::json;

    use super::{parse_usage_probe_outcome, parse_usage_snapshot};

    #[test]
    fn parses_claude_2_1_346_limits_array_model_scoped_and_unavailable_cases() {
        // Real 2.1.346 reply shape: Fable appears in both `model_scoped` and `limits[]`,
        // legacy `five_hour` matches `session` — must deduplicate cleanly to 3 windows.
        let reply = json!({
            "rate_limits_available": true,
            "subscription_type": "max",
            "rate_limits": {
                "five_hour": { "utilization": 14.2, "resets_at": "2026-12-12T22:00:00Z" },
                "seven_day": { "utilization": 41.8, "resets_at": "2026-12-19T00:00:00Z" },
                "model_scoped": [
                    { "display_name": "Fable", "utilization": 65.0, "resets_at": "2026-12-19T00:00:00Z" }
                ],
                "limits": [
                    { "kind": "session", "percent": 14.2, "resets_at": "2026-12-12T22:00:00Z" },
                    { "kind": "weekly_all", "percent": 41.8, "resets_at": "2026-12-19T00:00:00Z" },
                    {
                        "kind": "weekly_scoped",
                        "percent": 65.0,
                        "resets_at": "2026-12-19T00:00:00Z",
                        "scope": { "model": { "display_name": "Fable" } }
                    }
                ]
            }
        });
        let snap = parse_usage_snapshot(&reply).expect("parse claude limits");
        assert_eq!(snap.plan.as_deref(), Some("Max"));
        assert_eq!(snap.windows.len(), 3);
        assert_eq!(snap.windows[0].used_percent, 14);
        assert_eq!(snap.windows[1].used_percent, 41);
        assert_eq!(snap.windows[2].label.as_deref(), Some("Fable"));
        assert_eq!(snap.windows[2].used_percent, 65);

        assert_eq!(
            parse_usage_probe_outcome(&json!({ "rate_limits_available": false })),
            UsageProbeOutcome::Unavailable
        );
        assert_eq!(
            parse_usage_probe_outcome(
                &json!({ "rate_limits_available": true, "rate_limits": null })
            ),
            UsageProbeOutcome::TransientFailure
        );
        assert_eq!(
            parse_usage_probe_outcome(&json!({
                "rate_limits_available": true,
                "rate_limits": { "five_hour": null, "seven_day": null }
            })),
            UsageProbeOutcome::TransientFailure
        );
    }
}
