use serde_json::Value;

use super::{BridgeEvent, Inbound, SdkBridge};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::session_event::{
        SessionNotice, SessionNoticeLevel, SessionScopedEvent, UsageLimitNotice,
    },
    usage::UsageWindow,
};

const FIVE_HOURS: u32 = 5 * 60;
const WEEK: u32 = 7 * 24 * 60;
const LAST_SECOND: i64 = 253_402_300_799;
const ROUNDING_ERROR: f64 = 1e-6;

fn window(kind: &str) -> (Option<&'static str>, Option<u32>, &'static str) {
    match kind {
        "five_hour" => (None, Some(FIVE_HOURS), "5-hour"),
        "seven_day" => (None, Some(WEEK), "weekly"),
        "seven_day_opus" => (Some("Opus"), Some(WEEK), "weekly Opus"),
        "seven_day_sonnet" => (Some("Sonnet"), Some(WEEK), "weekly Sonnet"),
        "overage" | "seven_day_overage_included" => (Some("extra usage"), None, "extra usage"),
        _ => (None, None, "usage"),
    }
}

impl SdkBridge {
    pub(super) fn rate_limit(sdk: &Value, inbound: &mut Inbound) {
        let info = &sdk["rate_limit_info"];
        let raw_level = match info.get("status").and_then(Value::as_str) {
            Some("allowed") => SessionNoticeLevel::Info,
            Some("allowed_warning") => SessionNoticeLevel::Warning,
            Some("rejected") => SessionNoticeLevel::Error,
            _ => return,
        };
        let kind = info.get("rateLimitType").and_then(Value::as_str);
        if raw_level == SessionNoticeLevel::Info && kind.is_none() {
            return;
        }
        let kind = kind.filter(|kind| kind.len() <= 64).unwrap_or("usage");
        let (label, window_minutes, span) = window(kind);
        let used_percent = info
            .get("utilization")
            .and_then(Value::as_f64)
            .filter(|used| used.is_finite())
            .map(|used| (used * 100.0 + ROUNDING_ERROR).floor().clamp(0.0, 100.0) as u8);
        let level = if raw_level == SessionNoticeLevel::Warning
            && used_percent.is_some_and(|pct| pct < 80)
        {
            SessionNoticeLevel::Info
        } else {
            raw_level
        };
        let used = used_percent
            .map(|used| format!(" ({used}% used)"))
            .unwrap_or_default();
        let text = match level {
            SessionNoticeLevel::Error => format!("You've reached your Claude {span} limit{used}."),
            SessionNoticeLevel::Warning => {
                format!("You're close to your Claude {span} limit{used}.")
            }
            SessionNoticeLevel::Info => format!("Your Claude {span} limit is clear{used}."),
        };
        let resets_at = info
            .get("resetsAt")
            .and_then(Value::as_i64)
            .filter(|at| (0..=LAST_SECOND).contains(at));
        if let Some(pct) = used_percent
            && window_minutes.is_some()
        {
            inbound.events.push(BridgeEvent::RateLimitWindow {
                limit_reached: level == SessionNoticeLevel::Error,
                window: UsageWindow {
                    label: label.map(str::to_owned),
                    used_percent: pct,
                    window_minutes,
                    resets_at,
                },
            });
        }
        let (Ok(identity), Ok(text), Ok(source), Ok(provider)) = (
            RequiredText::new("noticeIdentity", format!("usage-limit:{kind}")),
            RequiredText::new("noticeText", text),
            RequiredText::new("noticeSource", "claude code"),
            RequiredText::new("usageProvider", "Claude"),
        ) else {
            return;
        };
        let label = label.and_then(|label| RequiredText::new("usageLabel", label).ok());
        inbound
            .session
            .push(SessionScopedEvent::Notice(SessionNotice {
                identity: Some(identity),
                diagnostic: false,
                level,
                text,
                source: Some(source),
                usage_limit: Some(UsageLimitNotice {
                    provider,
                    label,
                    used_percent,
                    window_minutes,
                    resets_at,
                }),
            }));
    }
}
