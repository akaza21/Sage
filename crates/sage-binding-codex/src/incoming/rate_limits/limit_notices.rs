use sage_acp_protocol::{
    contract::RequiredText,
    intent::session_event::{SessionNotice, SessionNoticeLevel, UsageLimitNotice},
};

use super::RateLimitBucket;

const WARN_PERCENT: i64 = 80;

impl RateLimitBucket {
    pub(crate) fn limit_notices(&self) -> Vec<SessionNotice> {
        let bucket = self.id.as_deref().unwrap_or("default");
        self.windows
            .iter()
            .filter_map(|window| {
                let used = window.used_percent.clamp(0, 100);
                let (level, text) = if used >= 100 {
                    let text = format!("You've reached a Codex usage limit ({used}% used).");
                    (SessionNoticeLevel::Error, text)
                } else if used >= WARN_PERCENT {
                    let text = format!("You're close to a Codex usage limit ({used}% used).");
                    (SessionNoticeLevel::Warning, text)
                } else {
                    let text = format!("Your Codex usage limit is clear ({used}% used).");
                    (SessionNoticeLevel::Info, text)
                };
                let minutes = window
                    .minutes
                    .and_then(|minutes| u32::try_from(minutes).ok().filter(|m| *m > 0));
                let span = minutes.map_or_else(String::new, |minutes| minutes.to_string());
                Some(SessionNotice {
                    identity: Some(
                        RequiredText::new("noticeIdentity", format!("usage-limit:{bucket}:{span}"))
                            .ok()?,
                    ),
                    level,
                    diagnostic: false,
                    text: RequiredText::new("noticeText", text).ok()?,
                    source: Some(RequiredText::new("noticeSource", "codex").ok()?),
                    usage_limit: Some(UsageLimitNotice {
                        provider: RequiredText::new("usageProvider", "Codex").ok()?,
                        label: self
                            .name
                            .as_deref()
                            .and_then(|name| RequiredText::new("usageLabel", name).ok()),
                        used_percent: u8::try_from(used).ok(),
                        window_minutes: minutes,
                        resets_at: window.resets_at.filter(|at| *at >= 0),
                    }),
                })
            })
            .collect()
    }
}
