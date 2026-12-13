//! Headerless per-provider compact usage popovers & split-arc quota math
//! for the 3 subscription provider rings (Codex, Claude, Antigravity).

use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{Icon, IconName, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_acp_service::{HarnessQuotaDto, ProviderUsageSummaryDto, QuotaWindowDto};
use sage_domain::harness::{HarnessBrand, HarnessDefinition};

use super::AgentSidebar;
use crate::agent::brand_color;
use crate::state::WorkbenchState;
use crate::theme::{SagePalette, harness_brand_icon};

/// Summary extracted for one provider ring (`5-hour` and `weekly` used percentages,
/// `None` when no quota data is available so the ring draws track-only instead of fake 100%).
#[derive(Debug, Clone)]
pub(super) struct ProviderQuotaView {
    pub brand: HarnessBrand,
    pub display_name: &'static str,
    pub binding_id: &'static str,
    pub plan: Option<String>,
    pub available: bool,
    pub five_hr_used: Option<u8>,
    pub weekly_used: Option<u8>,
    pub remaining_credits: Option<f64>,
    pub stale_age: Option<String>,
    pub rows: Vec<QuotaRowView>,
    pub unavailable_hint: &'static str,
}

#[derive(Debug, Clone)]
pub(super) struct QuotaRowView {
    pub label: String,
    pub remaining_pct: u8,
    pub reset_label: Option<String>,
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
    let (display_name, binding_id, sign_in_hint) =
        provider_spec(brand).unwrap_or(("Provider", "", "Configure in Settings"));
    let def = harnesses.iter().find(|h| h.brand == Some(brand));
    let installed = def.is_some_and(|h| h.install_state != "not_installed");
    let available = def.is_some_and(|h| h.install_state == "available");

    let quota: Option<&HarnessQuotaDto> = usage.and_then(|u| {
        u.quotas.iter().find(|q| {
            q.harness_id == binding_id
                || def.is_some_and(|d| {
                    q.harness_id == d.id || d.binding_id.as_deref() == Some(q.harness_id.as_str())
                })
        })
    });

    let Some(quota) = quota else {
        let hint = if !installed {
            "Not installed · manage in Settings"
        } else if !available {
            "Checking CLI availability…"
        } else {
            sign_in_hint
        };
        return ProviderQuotaView {
            brand,
            display_name,
            binding_id,
            plan: None,
            available,
            five_hr_used: None,
            weekly_used: None,
            remaining_credits: None,
            stale_age: None,
            rows: Vec::new(),
            unavailable_hint: hint,
        };
    };

    let (mut five_hr_used, mut weekly_used): (Option<u8>, Option<u8>) = (None, None);
    let mut rows = Vec::new();
    for w in &quota.windows {
        let used = w.used_percent.round().clamp(0.0, 100.0) as u8;
        let rem = 100u8.saturating_sub(used);
        if w.window_minutes <= 360 {
            five_hr_used = Some(five_hr_used.map_or(used, |cur| cur.max(used)));
        } else {
            weekly_used = Some(weekly_used.map_or(used, |cur| cur.max(used)));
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
        plan: quota.plan.clone(),
        available,
        five_hr_used,
        weekly_used,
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

/// Renders the finalized **headerless** per-provider compact usage popover (`388px` wide,
/// single-line `[Label] [Slim 4px bar] [XX% left] [Reset]` rows matching `akaza-usage-agy.png`).
///
/// Never renders a `"Usage"` header and never mixes providers.
pub(super) fn render_provider_usage_popover(
    view: &ProviderQuotaView,
    state: &Entity<WorkbenchState>,
    close_sidebar: Option<&Entity<AgentSidebar>>,
    palette: SagePalette,
) -> AnyElement {
    let color = brand_color(Some(view.brand), &palette);
    let refresh_st = state.clone();
    let settings_st = state.clone();
    let close_sb = close_sidebar.cloned();
    let close_brand = view.brand;

    let mut card = v_flex()
        .id(SharedString::from(format!("usage-pop-{}", view.binding_id)))
        .w(px(388.0))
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
                .child(harness_brand_icon(Some(view.brand), 14.0, color))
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
                        .size(px(22.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(move |s| s.bg(palette.row_hover))
                        .on_click(move |_, _, cx| {
                            refresh_st.read(cx).runtime.spawn_quota_probe();
                        })
                        .child(
                            Icon::new(AssetIcon::RotateCw)
                                .size(px(11.5))
                                .text_color(palette.text_muted),
                        ),
                )
                .when_some(close_sb, |row, sb| {
                    row.child(
                        div()
                            .id(SharedString::from(format!("usage-cls-{}", view.binding_id)))
                            .size(px(22.0))
                            .rounded(px(6.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .hover(move |s| s.bg(palette.row_hover))
                            .on_click(move |_, _, cx| {
                                sb.update(cx, |this, cx| {
                                    this.hovered_usage_brand = None;
                                    this.dismissed_hover_brand = Some(close_brand);
                                    this.close_popover(cx);
                                });
                            })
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
                    .child(view.unavailable_hint),
            )
            .child(
                h_flex().pt(px(2.0)).justify_end().child(
                    div()
                        .id(SharedString::from(format!("usage-cfg-{}", view.binding_id)))
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(6.0))
                        .bg(palette.fill_soft)
                        .cursor_pointer()
                        .hover(move |s| s.bg(palette.fill_active))
                        .text_size(px(11.0))
                        .text_color(palette.text_secondary)
                        .on_click(move |_, _, cx| {
                            settings_st.update(cx, |s, cx| s.open_settings(cx));
                        })
                        .child("Settings"),
                ),
            );
    } else {
        let max_chars = view
            .rows
            .iter()
            .map(|r| r.label.chars().count())
            .max()
            .unwrap_or(0);
        let label_w = match max_chars {
            13.. => 128.0,
            8..=12 => 88.0,
            _ => 64.0,
        };
        let has_any_reset = view.rows.iter().any(|r| r.reset_label.is_some());
        for row in &view.rows {
            let low = row.remaining_pct <= 20;
            let bar_color = if low {
                palette.warning
            } else if palette.is_dark {
                palette.text_primary
            } else {
                palette.text_body
            };
            let fill_ratio = (f32::from(row.remaining_pct) / 100.0).clamp(0.0, 1.0);
            card = card.child(
                h_flex()
                    .w_full()
                    .h(px(22.0))
                    .gap(px(10.0))
                    .items_center()
                    .child(
                        div()
                            .w(px(label_w))
                            .flex_shrink_0()
                            .truncate()
                            .text_size(px(12.0))
                            .text_color(palette.text_muted)
                            .child(row.label.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(68.0))
                            .h(px(4.0))
                            .rounded_full()
                            .bg(palette.hairline_strong)
                            .overflow_hidden()
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(fill_ratio))
                                    .rounded_full()
                                    .bg(bar_color),
                            ),
                    )
                    .child(
                        h_flex()
                            .w(px(56.0))
                            .flex_shrink_0()
                            .justify_end()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if low {
                                palette.warning
                            } else {
                                palette.text_primary
                            })
                            .child(format!("{}% left", row.remaining_pct)),
                    )
                    .when(has_any_reset, |r| {
                        r.child(
                            h_flex()
                                .w(px(46.0))
                                .flex_shrink_0()
                                .justify_end()
                                .text_size(px(11.0))
                                .text_color(palette.text_dim)
                                .child(row.reset_label.clone().unwrap_or_default()),
                        )
                    }),
            );
        }
        if let Some(credits) = view.remaining_credits {
            card = card.child(
                h_flex()
                    .pt(px(2.0))
                    .border_t_1()
                    .border_color(palette.hairline)
                    .justify_between()
                    .text_size(px(11.0))
                    .child(div().text_color(palette.text_muted).child("Credits"))
                    .child(
                        div()
                            .text_color(palette.text_secondary)
                            .child(format!("{credits:.0} left")),
                    ),
            );
        }
        if let Some(age) = view.stale_age.as_ref() {
            card = card.child(
                div()
                    .pt(px(1.0))
                    .text_size(px(10.5))
                    .text_color(palette.text_dim)
                    .child(age.clone()),
            );
        }
    }

    card.into_any_element()
}
