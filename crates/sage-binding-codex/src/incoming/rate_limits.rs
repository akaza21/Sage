use serde_json::{Map, Value};

use sage_acp_protocol::usage::{MAX_USAGE_WINDOWS, UsageSnapshot};

mod limit_notices;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Window {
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
        self.merge(bucket);
    }

    fn merge(&mut self, bucket: RateLimitBucket) {
        if let Some(known) = self.buckets.iter_mut().find(|known| known.id == bucket.id) {
            *known = bucket;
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
        .filter_map(|key| {
            let window = value.get(key)?.as_object()?;
            let number = |key| window.get(key).and_then(Value::as_i64);
            Some(Window {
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
