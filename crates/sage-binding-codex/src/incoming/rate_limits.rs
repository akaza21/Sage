use serde_json::{Map, Value};

use sage_acp_protocol::usage::{MAX_USAGE_WINDOWS, UsageSnapshot};

mod limit_notices;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Window {
    slot: u8,
    used_percent: i64,
    minutes: Option<i64>,
    resets_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitBucket {
    id: Option<String>,
    name: Option<String>,
    plan: Option<String>,
    windows: Vec<Window>,
    reached: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RateLimits {
    buckets: Vec<RateLimitBucket>,
    default_id: Option<String>,
    ordinary_usage_allowed: Option<bool>,
}

impl RateLimits {
    pub(crate) fn read(result: &Map<String, Value>) -> Option<Self> {
        let default = result.get("rateLimits").and_then(Value::as_object);
        let by_id = result.get("rateLimitsByLimitId").and_then(Value::as_object);
        let default_key = default.and_then(|default| {
            by_id?
                .iter()
                .find(|(_, value)| value.as_object() == Some(default))
                .map(|(key, _)| key.as_str())
        });
        let mut limits = Self {
            ordinary_usage_allowed: result.get("ordinaryUsageAllowed").and_then(Value::as_bool),
            ..Self::default()
        };
        if let Some(default) = default.and_then(|value| bucket(value, default_key)) {
            limits.default_id.clone_from(&default.id);
            limits.merge(default);
        }
        for named in by_id
            .into_iter()
            .flatten()
            .filter_map(|(id, value)| bucket(value.as_object()?, Some(id)))
        {
            limits.merge(named);
        }
        (!limits.buckets.is_empty() || limits.ordinary_usage_allowed.is_some()).then_some(limits)
    }

    pub(crate) fn push(&mut self, mut bucket: RateLimitBucket) {
        if bucket.id.is_none() {
            bucket.id.clone_from(&self.default_id);
        }
        if self.buckets.is_empty() && self.default_id.is_none() {
            self.default_id.clone_from(&bucket.id);
        }
        self.merge_sparse(bucket);
    }

    fn merge(&mut self, bucket: RateLimitBucket) {
        if let Some(known) = self.buckets.iter_mut().find(|known| known.id == bucket.id) {
            *known = bucket;
        } else if self.buckets.len() < MAX_USAGE_WINDOWS {
            self.buckets.push(bucket);
        }
    }

    fn merge_sparse(&mut self, bucket: RateLimitBucket) {
        if let Some(known) = self.buckets.iter_mut().find(|known| known.id == bucket.id) {
            if bucket.name.is_some() {
                known.name = bucket.name;
            }
            if bucket.plan.is_some() {
                known.plan = bucket.plan;
            }
            known.reached = bucket.reached;
            for incoming in bucket.windows {
                let exact = incoming
                    .minutes
                    .and_then(|mins| known.windows.iter().position(|w| w.minutes == Some(mins)));
                let slot_idx = exact.or_else(|| {
                    known.windows.iter().position(|w| {
                        (w.minutes.is_none() || incoming.minutes.is_none())
                            && w.slot == incoming.slot
                    })
                });
                if let Some(idx) = slot_idx {
                    let existing = &mut known.windows[idx];
                    existing.used_percent = incoming.used_percent;
                    if incoming.minutes.is_some() {
                        existing.minutes = incoming.minutes;
                    }
                    if incoming.resets_at.is_some() {
                        existing.resets_at = incoming.resets_at;
                    }
                } else if known.windows.len() < MAX_USAGE_WINDOWS {
                    known.windows.push(incoming);
                }
            }
        } else if self.buckets.len() < MAX_USAGE_WINDOWS {
            self.buckets.push(bucket);
        }
    }

    pub(crate) fn snapshot(&self) -> UsageSnapshot {
        let default = self
            .buckets
            .iter()
            .find(|bucket| bucket.id == self.default_id);
        let mut snapshot = UsageSnapshot {
            limit_reached: self.ordinary_usage_allowed.map_or_else(
                || default.is_some_and(|bucket| bucket.reached),
                |allowed| !allowed,
            ),
            ..UsageSnapshot::default()
        };
        if let Some(plan) = default
            .into_iter()
            .chain(&self.buckets)
            .find_map(|bucket| bucket.plan.as_deref())
        {
            snapshot.set_plan(plan);
        }
        for bucket in default.into_iter().chain(
            self.buckets
                .iter()
                .filter(|bucket| bucket.id != self.default_id),
        ) {
            for window in &bucket.windows {
                snapshot.push(
                    bucket.name.as_deref(),
                    window.used_percent,
                    window.minutes,
                    window.resets_at,
                );
            }
        }
        snapshot
    }
}

pub(crate) fn pushed_bucket(params: &Map<String, Value>) -> Option<RateLimitBucket> {
    bucket(params.get("rateLimits")?.as_object()?, None)
}

fn bucket(value: &Map<String, Value>, key: Option<&str>) -> Option<RateLimitBucket> {
    let windows: Vec<Window> = ["primary", "secondary"]
        .into_iter()
        .enumerate()
        .filter_map(|(slot, key)| {
            let window = value.get(key)?.as_object()?;
            let number = |key| window.get(key).and_then(Value::as_i64);
            Some(Window {
                slot: slot as u8,
                used_percent: number("usedPercent")?,
                minutes: number("windowDurationMins"),
                resets_at: number("resetsAt"),
            })
        })
        .collect();
    let reached = value
        .get("rateLimitReachedType")
        .is_some_and(|reached| !reached.is_null())
        || value.get("spendControlReached") == Some(&Value::Bool(true));
    (!windows.is_empty() || reached).then(|| RateLimitBucket {
        id: text(value, "limitId")
            .or_else(|| key.filter(|key| key.len() <= 128).map(str::to_owned)),
        name: text(value, "limitName"),
        plan: text(value, "planType").filter(|plan| plan != "unknown"),
        windows,
        reached,
    })
}

fn text(value: &Map<String, Value>, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|text| text.len() <= 128)
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{RateLimits, pushed_bucket};

    #[test]
    fn sparse_rate_limit_push_preserves_weekly_window_and_plan() {
        let initial = json!({
            "rateLimits": {
                "limitId": "default",
                "planType": "plus",
                "primary": { "usedPercent": 12, "windowDurationMins": 300, "resetsAt": 1_800_000_000 },
                "secondary": { "usedPercent": 35, "windowDurationMins": 10080, "resetsAt": 1_800_500_000 }
            }
        });
        let mut limits = RateLimits::read(initial.as_object().unwrap()).expect("read initial");
        let sparse = json!({
            "rateLimits": {
                "primary": { "usedPercent": 18, "windowDurationMins": 300 }
            }
        });
        limits.push(pushed_bucket(sparse.as_object().unwrap()).expect("sparse push"));
        let snap = limits.snapshot();
        assert_eq!(snap.plan.as_deref(), Some("Plus"));
        assert_eq!(snap.windows.len(), 2);
        assert_eq!(snap.windows[0].used_percent, 18);
        assert_eq!(snap.windows[0].resets_at, Some(1_800_000_000));
        assert_eq!(snap.windows[1].used_percent, 35);

        // Reset clears previous account's Weekly/plan so subsequent sparse push does not bleed.
        limits = RateLimits::default();
        let next_acct = json!({
            "rateLimits": {
                "primary": { "usedPercent": 4 }
            }
        });
        limits.push(pushed_bucket(next_acct.as_object().unwrap()).expect("next push"));
        limits.push(pushed_bucket(next_acct.as_object().unwrap()).expect("repeat durationless"));
        let next_snap = limits.snapshot();
        assert_eq!(next_snap.plan, None);
        assert_eq!(
            next_snap.windows.len(),
            1,
            "durationless pushes match by slot"
        );
        assert_eq!(next_snap.windows[0].used_percent, 4);
        // Subsequent push supplying windowDurationMins upgrades the durationless slot in place.
        limits.push(pushed_bucket(sparse.as_object().unwrap()).expect("300m upgrade"));
        let upgraded = limits.snapshot();
        assert_eq!(upgraded.windows.len(), 1);
        assert_eq!(upgraded.windows[0].window_minutes, Some(300));
        assert_eq!(upgraded.windows[0].used_percent, 18);
    }
}
