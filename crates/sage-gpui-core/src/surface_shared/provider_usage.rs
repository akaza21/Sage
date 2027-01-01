use sage_core::time::now_millis;
use sage_db::provider_usage::{HarnessQuotaSummary, QuotaWindowSummary};
use sage_domain::harness::HarnessBrand;

use crate::settings_shared::harness_readiness::{HarnessCardState, classify_harness_readiness};
use crate::state::WorkbenchState;

const SHORT_WINDOW_MINUTES: i64 = 6 * 60;
const DAY_MINUTES: i64 = 24 * 60;
const FRESH_MINUTES: i64 = 5;

#[derive(Clone, PartialEq)]
pub struct ProviderUsage {
    pub brand: HarnessBrand,
    pub name: &'static str,
    pub harness_id: Option<String>,
    pub can_sign_in: bool,
    pub available: bool,
    pub plan: Option<String>,
    pub short_used: Option<u8>,
    pub long_used: Option<(u8, &'static str)>,
    pub credits: Option<f64>,
    pub stale_age: Option<String>,
    pub limits: Vec<UsageLimit>,
    pub hint: String,
}

#[derive(Clone, PartialEq)]
pub struct UsageLimit {
    pub label: String,
    pub left: u8,
    pub resets_in: Option<String>,
}

pub fn provider_usage(brand: HarnessBrand, state: &WorkbenchState) -> ProviderUsage {
    let (name, binding_id, sign_in) = match brand {
        HarnessBrand::Codex => ("Codex", "codex-app-server", "Sign in via `codex login`"),
        HarnessBrand::Claude => (
            "Claude",
            "claude-code-sdk",
            "Sign in via `claude auth login` (API billing has no quota window)",
        ),
        HarnessBrand::Antigravity => ("Antigravity", "antigravity-acp", "Sign in via `agy login`"),
        _ => ("Provider", "", "Configure in Settings"),
    };
    let mut harnesses = state.harnesses.iter();
    let harness = harnesses.find(|harness| harness.brand == Some(brand));
    let is = |install_state| harness.is_some_and(|it| it.install_state == install_state);
    let is_installed = harness.is_some() && !is("notInstalled");
    let own_sign_in = harness.and_then(|it| it.sign_in.as_ref());
    let mut quotas = state.provider_usage.iter().flat_map(|usage| &usage.quotas);
    let quota = quotas.find(|quota| {
        let id = &quota.harness_id;
        id == binding_id
            || harness.is_some_and(|it| it.id == *id || it.binding_id.as_ref() == Some(id))
    });
    let hint = if quota.is_none() && !is_installed {
        "Not installed · install or locate binary in Settings".to_owned()
    } else if quota.is_none() && (is("detecting") || harness.is_some_and(|it| it.version_checking))
    {
        format!("Checking {name}…")
    } else if quota.is_none() && is("unavailable") {
        "Needs setup · check configuration in Settings".to_owned()
    } else {
        let sign_in = own_sign_in.map_or_else(
            || sign_in.to_owned(),
            |own| format!("Sign in via `{}`", own.command),
        );
        match harness.map(classify_harness_readiness) {
            Some(HarnessCardState::NeedsSignIn) => sign_in,
            _ => format!("No usage reported yet. If you are signed out: {sign_in}"),
        }
    };
    let now = now_millis();
    let windows = quota.map_or(&[][..], |quota| &quota.windows);
    let (short, long): (Vec<_>, Vec<_>) = windows
        .iter()
        .partition(|window| window.window_minutes <= SHORT_WINDOW_MINUTES);
    let fullest = long.into_iter().rev().max_by_key(|window| used(window));
    ProviderUsage {
        brand,
        name,
        harness_id: harness.map(|it| it.id.clone()),
        can_sign_in: is_installed && own_sign_in.is_some(),
        available: is("available"),
        plan: quota.and_then(|quota| quota.plan.clone()),
        short_used: short.into_iter().map(used).max(),
        long_used: fullest.map(|window| {
            let is_daily = window.window_minutes <= DAY_MINUTES;
            (used(window), if is_daily { "1d" } else { "7d" })
        }),
        credits: quota.and_then(|quota| quota.remaining_credits),
        stale_age: quota.and_then(|quota| stale_age(quota, now)),
        limits: windows
            .iter()
            .map(|window| UsageLimit {
                label: window_label(brand, window),
                left: 100 - used(window),
                resets_in: window.resets_at_ms.map(|at| countdown(at - now)),
            })
            .collect(),
        hint,
    }
}

fn used(window: &QuotaWindowSummary) -> u8 {
    window.used_percent.round().clamp(0.0, 100.0) as u8
}

fn stale_age(quota: &HarnessQuotaSummary, now: i64) -> Option<String> {
    let age = now - quota.updated_at_ms;
    let minutes = age / 60_000;
    (age > FRESH_MINUTES * 60_000).then(|| match minutes / 60 {
        0 => format!("Updated {minutes}m ago"),
        hours => format!("Updated {hours}h ago"),
    })
}

fn window_label(brand: HarnessBrand, window: &QuotaWindowSummary) -> String {
    let given = window.label.as_deref().map_or("", str::trim);
    match (brand, given, window.window_minutes) {
        (HarnessBrand::Claude, "5h", _) => "5-hour",
        (HarnessBrand::Claude, "7d", _) => "Weekly",
        (_, "", ..=SHORT_WINDOW_MINUTES) => "5-hour",
        (_, "", ..=DAY_MINUTES) => "Daily",
        (_, "", _) => "Weekly",
        _ => given,
    }
    .to_owned()
}

fn countdown(left_ms: i64) -> String {
    let seconds = left_ms / 1000;
    if seconds <= 0 {
        return "soon".to_owned();
    }
    let minutes = seconds / 60;
    match (minutes / 1440, minutes / 60 % 24, minutes % 60) {
        (0, 0, minutes) => format!("{}m", minutes.max(1)),
        (0, hours, 0) => format!("{hours}h"),
        (0, hours, minutes) => format!("{hours}h {minutes}m"),
        (days, 0, _) => format!("{days}d"),
        (days, hours, _) => format!("{days}d {hours}h"),
    }
}
