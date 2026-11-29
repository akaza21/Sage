use serde_json::{Value, json};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{BridgeEvent, Inbound, SdkBridge};
use crate::acp::goal::NativeRpcReply;
use sage_acp_protocol::usage::{TurnSpendReport, UsageSnapshot};

const FIVE_HOURS: i64 = 5 * 60;
const SEVEN_DAYS: i64 = 7 * 24 * 60;

/// Claude Code's plan windows, in its `/usage` order: the label that tells
/// a model's own window apart from a plan-wide one, the window's length, and
/// whether reaching it stops every model.
const WINDOWS: [(&str, Option<&str>, i64, bool); 4] = [
    ("five_hour", None, FIVE_HOURS, true),
    ("seven_day", None, SEVEN_DAYS, true),
    ("seven_day_opus", Some("Opus"), SEVEN_DAYS, false),
    ("seven_day_sonnet", Some("Sonnet"), SEVEN_DAYS, false),
];

#[derive(Debug, Clone, PartialEq)]
pub(in crate::acp::bindings::claude::sdk) enum UsageReply {
    Limits(UsageSnapshot),
    /// Plan limits do not apply: an API key, or a cloud provider's account.
    Unsupported,
}

impl SdkBridge {
    /// Holds a main-thread model call's prompt, cached or not, plus its
    /// reply. Claude Code's synthetic error replies state no prompt and
    /// leave the count as it was; counts too large to add up make it unknown,
    /// which is stated at once.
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

    /// States what the context holds; zero says the count is unknown, as no
    /// model call ever sends an empty context.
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

pub(super) fn turn_spend(sdk: &Value) -> Option<TurnSpendReport> {
    let usage = &sdk["usage"];
    let mut input_tokens = count(usage, "input_tokens");
    let mut output_tokens = count(usage, "output_tokens");
    let mut cache_read_tokens = count(usage, "cache_read_input_tokens");
    let mut cache_write_tokens = count(usage, "cache_creation_input_tokens");
    let mut summed_cost = 0.0_f64;
    let mut has_model_cost = false;
    let mut primary_model: Option<(String, u64, f64)> = None;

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
        if input_tokens == 0
            && output_tokens == 0
            && cache_read_tokens == 0
            && cache_write_tokens == 0
        {
            input_tokens = model_in;
            output_tokens = model_out;
            cache_read_tokens = model_cr;
            cache_write_tokens = model_cw;
        }
    }

    let total_cost = sdk
        .get("total_cost_usd")
        .and_then(Value::as_f64)
        .filter(|cost| cost.is_finite() && *cost >= 0.0)
        .or_else(|| has_model_cost.then_some(summed_cost));
    let any_tokens = input_tokens
        .saturating_add(output_tokens)
        .saturating_add(cache_read_tokens)
        .saturating_add(cache_write_tokens)
        > 0;
    if !any_tokens && !total_cost.is_some_and(|cost| cost > 0.0) {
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
        .with_cost_usd(total_cost)
        .sanitized(),
    )
}

/// The read asks only for the limits; the transcript scan behind `/usage`'s
/// breakdown reads a week of local transcripts that Sage never shows.
pub(in crate::acp::bindings::claude::sdk) fn read_request() -> Value {
    json!({"subtype": "get_usage", "skip_behaviors": true})
}

pub(in crate::acp::bindings::claude::sdk) fn parse_usage_snapshot(
    reply: &Value,
) -> Option<UsageSnapshot> {
    match usage_reply(reply)? {
        UsageReply::Limits(snapshot) => Some(snapshot),
        UsageReply::Unsupported => None,
    }
}

/// A failed or unreadable reply is refused and leaves the last snapshot standing.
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
    // A model's weekly window can be listed both by its key and by name.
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
        // Whole percent used, rounded down so a window short of its cap
        // never shows as fully used.
        snapshot.push(label, used.floor() as i64, Some(minutes), resets_at);
    }
    Some(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sage_acp_protocol::usage::UsageWindow;

    fn window(label: Option<&str>, used: u8, minutes: u32, at: Option<i64>) -> UsageWindow {
        UsageWindow {
            label: label.map(str::to_owned),
            used_percent: used,
            window_minutes: Some(minutes),
            resets_at: at,
        }
    }

    #[test]
    fn a_plan_reports_each_window_with_its_reset_time() {
        let mut inbound = Inbound::default();
        answered(
            Some(&json!({
                "subscription_type": "max",
                "rate_limits_available": true,
                "rate_limits": {
                    "five_hour": {"utilization": 99.6, "resets_at": "2026-11-12T17:20:00Z"},
                    "seven_day": {"utilization": 55.0, "resets_at": "2026-11-18T03:37:00+00:00"},
                    "seven_day_opus": null,
                    "seven_day_sonnet": {"utilization": 100.0, "resets_at": null},
                    "model_scoped": [
                        {"display_name": "Sonnet", "utilization": 100.0, "resets_at": null},
                        {"display_name": "Fable", "utilization": 3, "resets_at": "2026-11-18T03:37:00.250Z"},
                    ],
                    "extra_usage": {"is_enabled": false},
                },
            })),
            &mut inbound,
        );
        assert_eq!(inbound.native, Some(NativeRpcReply::UsageRead));
        let Some(UsageReply::Limits(snapshot)) = inbound.usage else {
            panic!("limits");
        };
        assert_eq!(snapshot.plan.as_deref(), Some("Max"));
        assert!(!snapshot.limit_reached);
        assert_eq!(
            snapshot.windows,
            [
                window(None, 99, 300, Some(1_794_504_000)),
                window(None, 55, 10_080, Some(1_794_973_020)),
                window(Some("Sonnet"), 100, 10_080, None),
                window(Some("Fable"), 3, 10_080, Some(1_794_973_020)),
            ]
        );
    }

    #[test]
    fn an_account_without_plan_limits_is_unsupported_and_a_failed_read_is_refused() {
        let mut inbound = Inbound::default();
        answered(
            Some(
                &json!({"subscription_type": null, "rate_limits_available": false, "rate_limits": null}),
            ),
            &mut inbound,
        );
        assert_eq!(inbound.native, Some(NativeRpcReply::UsageRead));
        assert_eq!(inbound.usage, Some(UsageReply::Unsupported));
        for reply in [None, Some(json!({"rate_limits_available": true}))] {
            let mut inbound = Inbound::default();
            answered(reply.as_ref(), &mut inbound);
            assert_eq!(inbound.native, Some(NativeRpcReply::Rejected));
            assert_eq!(inbound.usage, None);
        }
    }
}
