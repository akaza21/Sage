use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{BridgeEvent, Inbound, SdkBridge};
use sage_acp_core::{MessageFields, NativeRpcReply};
use sage_acp_protocol::usage::{TurnSpendReport, UsageProbeOutcome, UsageSnapshot};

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
        if prompt_tokens(counts(usage, USAGE)) == Some(0) {
            return;
        }
        self.context_tokens = result_tokens(usage);
        if self.context_tokens.is_none() {
            self.report_context(0, inbound);
        }
    }

    pub(super) fn report_context(&self, used: u64, inbound: &mut Inbound) {
        inbound.push(BridgeEvent::Usage {
            used,
            size: self.context_size,
        });
    }
}

const USAGE: [&str; 4] = [
    "input_tokens",
    "output_tokens",
    "cache_read_input_tokens",
    "cache_creation_input_tokens",
];
const MODEL_USAGE: [&str; 4] = [
    "inputTokens",
    "outputTokens",
    "cacheReadInputTokens",
    "cacheCreationInputTokens",
];

type Tokens = [u64; 4];

fn counts(usage: &Value, keys: [&str; 4]) -> Tokens {
    keys.map(|key| usage.number(key).unwrap_or(0))
}

fn both(a: Tokens, b: Tokens, join: fn(u64, u64) -> u64) -> Tokens {
    std::array::from_fn(|index| join(a[index], b[index]))
}

fn prompt_tokens([input, _, read, written]: Tokens) -> Option<u64> {
    input.checked_add(read)?.checked_add(written)
}

pub(super) fn result_tokens(usage: &Value) -> Option<u64> {
    let tokens = counts(usage, USAGE);
    prompt_tokens(tokens)?.checked_add(tokens[1])
}

pub(super) fn context_window(sdk: &Value) -> Option<u64> {
    sdk.get("modelUsage")?
        .as_object()?
        .values()
        .filter_map(|usage| usage.number("contextWindow"))
        .max()
}

#[derive(Debug, Default)]
pub(super) struct SpendHighWater {
    cost_usd: f64,
    tokens: Tokens,
    seen_result: bool,
}

fn cost(entry: &Value, key: &str) -> Option<f64> {
    let cost = entry.get(key).and_then(Value::as_f64)?;
    (cost.is_finite() && cost >= 0.0).then_some(cost)
}

impl SpendHighWater {
    pub(super) fn turn_spend(&mut self, sdk: &Value) -> Option<TurnSpendReport> {
        let mut totals = Tokens::default();
        let mut models_cost = None;
        let mut primary: Option<(&String, f64, u64)> = None;
        for (model, entry) in sdk.object("modelUsage").into_iter().flatten() {
            let used = counts(entry, MODEL_USAGE);
            totals = both(totals, used, u64::saturating_add);
            let spent = cost(entry, "costUSD").unwrap_or(0.0);
            if entry.get("costUSD").is_some_and(Value::is_number) {
                *models_cost.get_or_insert(0.0) += spent;
            }
            let used = used.into_iter().fold(0, u64::saturating_add);
            if primary.is_none_or(|(_, cost, most)| spent > cost || (spent == cost && used > most))
            {
                primary = Some((model, spent, used));
            }
        }
        let by_model = totals != Tokens::default();
        let mut tokens = counts(&sdk["usage"], USAGE);
        if by_model {
            let before = std::mem::replace(&mut self.tokens, totals);
            let grew = self.seen_result && totals.iter().zip(&before).all(|(now, was)| now >= was);
            let share = if grew {
                both(totals, before, u64::saturating_sub)
            } else {
                totals
            };
            if share != Tokens::default() {
                tokens = share;
            }
        }
        let total_cost = cost(sdk, "total_cost_usd").or(models_cost);
        let turn_cost = total_cost.map(|total| {
            let before = std::mem::replace(&mut self.cost_usd, total);
            if self.seen_result && total >= before {
                total - before
            } else {
                total
            }
        });
        self.seen_result |= total_cost.is_some() || by_model;
        if tokens == Tokens::default() && turn_cost.is_none_or(|cost| cost <= 0.0) {
            return None;
        }
        let [
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
        ] = tokens;
        Some(
            TurnSpendReport {
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
                cost_micros: None,
                model_id: primary.map(|(model, ..)| model.clone()),
                provider_id: Some("anthropic".to_owned()),
            }
            .with_cost_usd(turn_cost)
            .sanitized(),
        )
    }
}

pub(in crate::sdk) fn read_request() -> Value {
    json!({"subtype": "get_usage", "skip_behaviors": true})
}

pub(in crate::sdk) fn parse_usage_probe_outcome(reply: &Value) -> UsageProbeOutcome {
    match usage_reply(reply) {
        Some(UsageReply::Limits(snapshot)) => UsageProbeOutcome::Limits(snapshot),
        Some(UsageReply::Unsupported) => UsageProbeOutcome::Unavailable,
        None => UsageProbeOutcome::TransientFailure,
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
    match reply.flag("rate_limits_available")? {
        false => Some(UsageReply::Unsupported),
        true => limits(reply).map(UsageReply::Limits),
    }
}

fn add_window(
    snapshot: &mut UsageSnapshot,
    window: &Value,
    percent: &str,
    (label, minutes, plan_wide): (Option<&str>, i64, bool),
) {
    let Some(used) = window.get(percent).and_then(Value::as_f64) else {
        return;
    };
    snapshot.limit_reached |= plan_wide && used >= 100.0;
    let resets_at = window
        .text("resets_at")
        .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
        .map(OffsetDateTime::unix_timestamp);
    snapshot.push(label, used.floor() as i64, Some(minutes), resets_at);
}

fn limits(reply: &Value) -> Option<UsageSnapshot> {
    let limits = reply.get("rate_limits")?.as_object()?;
    let mut snapshot = UsageSnapshot::default();
    if let Some(plan) = reply.text("subscription_type") {
        snapshot.set_plan(plan);
    }
    let named = WINDOWS
        .iter()
        .filter_map(|&(key, label, minutes, plan_wide)| {
            Some((limits.get(key)?, label, minutes, plan_wide))
        });
    let scoped = limits
        .list("model_scoped")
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
        add_window(
            &mut snapshot,
            window,
            "utilization",
            (label, minutes, plan_wide),
        );
    }
    // Claude Code 2.1.346+ also emits structured `rate_limits.limits[]` entries (`session`,
    // `weekly_all`, `weekly_scoped` with `scope.model.display_name`). Fill any missing windows.
    for entry in limits.list("limits").into_iter().flatten() {
        let (label, minutes, plan_wide) = match entry.text("kind") {
            Some("session") => (None, FIVE_HOURS, true),
            Some("weekly_all") => (None, SEVEN_DAYS, true),
            Some("weekly_scoped") => {
                let model = &entry["scope"]["model"];
                let name = model.text("display_name").map(str::trim);
                let Some(name) = name.filter(|name| !name.is_empty()) else {
                    continue;
                };
                (Some(name), SEVEN_DAYS, false)
            }
            _ => continue,
        };
        let already = snapshot.windows.iter().any(|w| {
            w.window_minutes == u32::try_from(minutes).ok() && w.label.as_deref() == label
        });
        if !already {
            add_window(&mut snapshot, entry, "percent", (label, minutes, plan_wide));
        }
    }
    (!snapshot.windows.is_empty() || snapshot.limit_reached || snapshot.plan.is_some())
        .then_some(snapshot)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{UsageProbeOutcome, parse_usage_probe_outcome};

    #[test]
    fn a_limit_reported_twice_shows_once_and_missing_limits_are_told_apart() {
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
        let UsageProbeOutcome::Limits(snap) = parse_usage_probe_outcome(&reply) else {
            panic!("parse claude limits");
        };
        assert_eq!(snap.plan.as_deref(), Some("Max"));
        let windows: Vec<_> = snap
            .windows
            .iter()
            .map(|window| (window.label.as_deref(), window.used_percent))
            .collect();
        assert_eq!(windows.len(), 3);
        assert_eq!((windows[0].1, windows[1].1), (14, 41));
        assert_eq!(windows[2], (Some("Fable"), 65));

        for (reply, expected) in [
            (
                json!({ "rate_limits_available": false }),
                UsageProbeOutcome::Unavailable,
            ),
            (
                json!({ "rate_limits_available": true, "rate_limits": null }),
                UsageProbeOutcome::TransientFailure,
            ),
            (
                json!({ "rate_limits_available": true, "rate_limits": { "five_hour": null } }),
                UsageProbeOutcome::TransientFailure,
            ),
        ] {
            assert_eq!(parse_usage_probe_outcome(&reply), expected, "{reply}");
        }
    }
}
