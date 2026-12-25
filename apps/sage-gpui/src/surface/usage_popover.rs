//! Headerless per-provider compact usage popovers & split-arc quota math
//! for the 3 subscription provider rings (Codex, Claude, Antigravity).

use std::rc::Rc;

use gpui::{
    AnyElement, App, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_service::{HarnessQuotaDto, ProviderUsageSummaryDto, QuotaWindowDto};
use sage_domain::harness::{HarnessBrand, HarnessDefinition};

pub(super) use super::usage_bars::UsageRowView as QuotaRowView;
use crate::agent::brand_color;
use crate::settings::{HarnessCardState, classify_harness_readiness};
use crate::state::{SettingsSection, WorkbenchState};
use crate::theme::{SagePalette, harness_mark_tinted};
use crate::ui::KeyboardStop as _;

pub(super) type CloseCard = Rc<dyn Fn(&mut App)>;

/// Summary extracted for one provider ring (`5-hour` and `weekly` used percentages,
/// `None` when no quota data is available so the ring draws track-only instead of fake 100%).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProviderQuotaView {
    pub brand: HarnessBrand,
    pub display_name: &'static str,
    pub binding_id: &'static str,
    pub harness_id: Option<String>,
    pub can_sign_in: bool,
    pub plan: Option<String>,
    pub available: bool,
    pub five_hr_used: Option<u8>,
    pub weekly_used: Option<u8>,
    pub weekly_window: &'static str,
    pub remaining_credits: Option<f64>,
    pub stale_age: Option<String>,
    pub rows: Vec<QuotaRowView>,
    pub unavailable_hint: String,
}

pub(super) fn provider_spec(
    brand: HarnessBrand,
) -> Option<(&'static str, &'static str, &'static str)> {
    match brand {
        HarnessBrand::Codex => Some(("Codex", "codex-app-server", "Sign in via `codex login`")),
        HarnessBrand::Claude => Some((
            "Claude",
            "claude-code-sdk",
            "Sign in via `claude auth login` (API billing has no quota window)",
        )),
        HarnessBrand::Antigravity => {
            Some(("Antigravity", "antigravity-acp", "Sign in via `agy login`"))
        }
        _ => None,
    }
}

pub(super) fn build_provider_quota_view(
    brand: HarnessBrand,
    harnesses: &[HarnessDefinition],
    usage: Option<&ProviderUsageSummaryDto>,
    now_ms: i64,
) -> ProviderQuotaView {
    let (display_name, binding_id, fallback_hint) =
        provider_spec(brand).unwrap_or(("Provider", "", "Configure in Settings"));
    let def = harnesses.iter().find(|h| h.brand == Some(brand));
    let installed = def.is_some_and(|h| h.install_state != "notInstalled");
    let available = def.is_some_and(|h| h.install_state == "available");
    let harness_id = def.map(|h| h.id.clone());
    let can_sign_in = installed && def.is_some_and(|h| h.sign_in.is_some());
    let sign_in_hint = def
        .and_then(|h| h.sign_in.as_ref())
        .map(|s| format!("Sign in via `{}`", s.command))
        .unwrap_or_else(|| fallback_hint.to_owned());
    let is_signed_out = def.map(classify_harness_readiness) == Some(HarnessCardState::NeedsSignIn);
    let sign_in_hint = if is_signed_out {
        sign_in_hint
    } else {
        format!("No usage reported yet. If you are signed out: {sign_in_hint}")
    };

    let quota: Option<&HarnessQuotaDto> = usage.and_then(|u| {
        u.quotas.iter().find(|q| {
            q.harness_id == binding_id
                || def.is_some_and(|d| {
                    q.harness_id == d.id || d.binding_id.as_deref() == Some(q.harness_id.as_str())
                })
        })
    });

    let detecting = def.is_some_and(|h| h.install_state == "detecting" || h.version_checking);
    let unavailable = def.is_some_and(|h| h.install_state == "unavailable");
    let Some(quota) = quota else {
        let hint = if !installed {
            "Not installed · install or locate binary in Settings".to_owned()
        } else if detecting {
            format!("Checking {display_name}…")
        } else if unavailable {
            "Needs setup · check configuration in Settings".to_owned()
        } else {
            sign_in_hint
        };
        return ProviderQuotaView {
            brand,
            display_name,
            binding_id,
            harness_id,
            can_sign_in,
            plan: None,
            available,
            five_hr_used: None,
            weekly_used: None,
            weekly_window: "7d",
            remaining_credits: None,
            stale_age: None,
            rows: Vec::new(),
            unavailable_hint: hint,
        };
    };

    let (mut five_hr_used, mut weekly_used): (Option<u8>, Option<u8>) = (None, None);
    let mut weekly_window = "7d";
    let mut rows = Vec::new();
    for w in &quota.windows {
        let used = w.used_percent.round().clamp(0.0, 100.0) as u8;
        let rem = 100u8.saturating_sub(used);
        if w.window_minutes <= 360 {
            five_hr_used = Some(five_hr_used.map_or(used, |cur| cur.max(used)));
        } else if weekly_used.is_none_or(|cur| used > cur) {
            weekly_used = Some(used);
            weekly_window = if w.window_minutes <= 1_440 {
                "1d"
            } else {
                "7d"
            };
        }
        rows.push(QuotaRowView {
            label: format_window_label(brand, w),
            remaining_pct: rem,
            reset_label: w
                .resets_at_ms
                .and_then(|ts| format_reset_countdown(ts, now_ms)),
        });
    }
    let stale_age = (now_ms - quota.updated_at_ms > 5 * 60_000).then(|| {
        let mins = ((now_ms - quota.updated_at_ms) / 60_000).max(1);
        if mins >= 60 {
            format!("Updated {}h ago", mins / 60)
        } else {
            format!("Updated {mins}m ago")
        }
    });

    ProviderQuotaView {
        brand,
        display_name,
        binding_id,
        harness_id,
        can_sign_in,
        plan: quota.plan.clone(),
        available,
        five_hr_used,
        weekly_used,
        weekly_window,
        remaining_credits: quota.remaining_credits,
        stale_age,
        rows,
        unavailable_hint: sign_in_hint,
    }
}

fn format_window_label(brand: HarnessBrand, w: &QuotaWindowDto) -> String {
    if let Some(lbl) = w.label.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return match (brand, lbl) {
            (HarnessBrand::Claude, "5h") => "5-hour".to_owned(),
            (HarnessBrand::Claude, "7d") => "Weekly".to_owned(),
            _ => lbl.to_owned(),
        };
    }
    if w.window_minutes <= 360 {
        "5-hour".to_owned()
    } else if w.window_minutes <= 1_440 {
        "Daily".to_owned()
    } else {
        "Weekly".to_owned()
    }
}

fn format_reset_countdown(resets_at_ms: i64, now_ms: i64) -> Option<String> {
    let diff_secs = (resets_at_ms - now_ms) / 1000;
    if diff_secs <= 0 {
        return Some("soon".to_owned());
    }
    let (mins, hours, days) = (diff_secs / 60, diff_secs / 3600, diff_secs / 86400);
    Some(match (days, hours % 24, mins % 60) {
        (d, h, _) if d >= 1 && h > 0 => format!("{d}d {h}h"),
        (d, _, _) if d >= 1 => format!("{d}d"),
        (_, _, m) if hours >= 1 && m > 0 => format!("{hours}h {m}m"),
        _ if hours >= 1 => format!("{hours}h"),
        _ => format!("{}m", mins.max(1)),
    })
}

pub(crate) const USAGE_CARD_W: f32 = 388.0;

/// Renders the finalized **headerless** per-provider compact usage popover (`388px` wide,
/// single-line `[Label] [Slim 4px bar] [XX% left] [Reset]` rows matching `akaza-usage-agy.png`).
///
/// Never renders a `"Usage"` header and never mixes providers.
pub(super) fn render_provider_usage_popover(
    view: &ProviderQuotaView,
    state: &Entity<WorkbenchState>,
    on_close: Option<CloseCard>,
    palette: SagePalette,
) -> AnyElement {
    let color = brand_color(Some(view.brand), &palette);
    let refresh_st = state.clone();
    let settings_st = state.clone();
    let settings_close = on_close.clone();
    let signin_st = state.clone();
    let signin_close = on_close.clone();
    let signin_hid = view.harness_id.clone();
    let refresh_hid = view.harness_id.clone();

    let mut card = v_flex()
        .id(SharedString::from(format!("usage-pop-{}", view.binding_id)))
        .w(px(USAGE_CARD_W))
        .rounded(px(11.0))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .p(px(12.0))
        .gap(px(6.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            h_flex()
                .h(px(22.0))
                .items_center()
                .gap(px(7.0))
                .child(harness_mark_tinted(
                    &sage_ui_model::HarnessMark::from_harness(
                        Some(view.brand),
                        view.display_name,
                        None,
                    ),
                    14.0,
                    color,
                    &palette,
                ))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text_primary)
                        .child(view.display_name),
                )
                .when_some(view.plan.as_ref(), |row, plan| {
                    row.child(
                        div()
                            .px(px(6.0))
                            .py(px(1.0))
                            .rounded_full()
                            .bg(palette.fill_soft)
                            .text_size(px(10.0))
                            .text_color(palette.text_muted)
                            .child(plan.clone()),
                    )
                })
                .child(div().flex_1())
                .child(
                    div()
                        .id(SharedString::from(format!("usage-ref-{}", view.binding_id)))
                        .button_stop("Refresh usage", &palette)
                        .size(px(22.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(palette.row_hover))
                        .on_click(move |_, _, cx| {
                            let trigger = match refresh_hid.clone() {
                                Some(harness_id) => {
                                    sage_acp_service::QuotaProbeTrigger::OnDemand { harness_id }
                                }
                                None => sage_acp_service::QuotaProbeTrigger::ManualRefresh,
                            };
                            refresh_st
                                .read(cx)
                                .runtime
                                .spawn_quota_probe_with_trigger(trigger);
                        })
                        .child(
                            Icon::new(AssetIcon::RotateCw)
                                .size(px(11.5))
                                .text_color(palette.text_muted),
                        ),
                )
                .when_some(on_close, |row, close| {
                    row.child(
                        div()
                            .id(SharedString::from(format!("usage-cls-{}", view.binding_id)))
                            .button_stop("Close", &palette)
                            .size(px(22.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(palette.row_hover))
                            .on_click(move |_, _, cx| close(cx))
                            .child(
                                Icon::new(IconName::Close)
                                    .size(px(12.0))
                                    .text_color(palette.text_muted),
                            ),
                    )
                }),
        );

    if view.rows.is_empty() {
        card = card
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(palette.text_muted)
                    .whitespace_normal()
                    .child(view.unavailable_hint.clone()),
            )
            .child(
                h_flex()
                    .pt(px(2.0))
                    .gap(px(6.0))
                    .justify_end()
                    .when(view.can_sign_in && signin_hid.is_some(), |row| {
                        let hid = signin_hid.clone().unwrap_or_default();
                        let st = signin_st.clone();
                        let close = signin_close.clone();
                        row.child(
                            div()
                                .id(SharedString::from(format!(
                                    "usage-sign-{}",
                                    view.binding_id
                                )))
                                .button_stop(
                                    "Sign in",
                                    &SagePalette {
                                        accent: palette.text_inverse,
                                        ..palette
                                    },
                                )
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(6.0))
                                .bg(palette.accent)
                                .cursor_pointer()
                                .hover(move |s| s.bg(palette.accent_hover))
                                .text_size(px(11.0))
                                .text_color(palette.text_inverse)
                                .on_click(move |_, _, cx| {
                                    if let Some(close) = &close {
                                        close(cx);
                                    }
                                    st.update(cx, |s, cx| {
                                        s.start_harness_sign_in_async(hid.clone(), cx);
                                    });
                                })
                                .child("Sign in"),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("usage-cfg-{}", view.binding_id)))
                            .button_stop("Settings", &palette)
                            .px(px(8.0))
                            .py(px(3.0))
                            .rounded(px(6.0))
                            .bg(palette.fill_soft)
                            .cursor_pointer()
                            .hover(move |s| s.bg(palette.fill_active))
                            .text_size(px(11.0))
                            .text_color(palette.text_secondary)
                            .on_click(move |_, _, cx| {
                                if let Some(close) = &settings_close {
                                    close(cx);
                                }
                                settings_st.update(cx, |s, cx| {
                                    s.open_settings_section(SettingsSection::Harnesses, cx);
                                });
                            })
                            .child("Settings"),
                    ),
            );
    } else {
        card = card.child(super::usage_bars::render_usage_bars(
            &view.rows,
            view.remaining_credits,
            view.stale_age.as_deref(),
            palette,
        ));
    }

    card.into_any_element()
}
