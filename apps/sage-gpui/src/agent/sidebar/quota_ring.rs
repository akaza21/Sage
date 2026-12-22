use gpui::{
    AnyElement, App, Div, Entity, Hsla, InteractiveElement as _, MouseButton, ParentElement as _,
    Pixels, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, div, hsla,
    prelude::FluentBuilder as _, px, rgb, svg,
};
use sage_acp_service::{ProviderUsageSummaryDto, QuotaProbeTrigger};
use sage_core::time::now_millis;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};

use super::usage_popover::{CloseCard, build_provider_quota_view, render_provider_usage_popover};
use crate::agent::brand_color;
use crate::state::WorkbenchState;
use crate::theme::{
    SagePalette, harness_brand_icon, split_ring_bot_svg_path, split_ring_top_svg_path,
    split_ring_track_svg_path,
};

pub(crate) const QUOTA_RING_BRANDS: [HarnessBrand; 3] = [
    HarnessBrand::Codex,
    HarnessBrand::Claude,
    HarnessBrand::Antigravity,
];

pub(crate) fn quota_card_bottom(brand: HarnessBrand, viewport_h: f32) -> Pixels {
    let beside_ring = match brand {
        HarnessBrand::Codex => 148.0,
        HarnessBrand::Antigravity => 80.0,
        _ => 114.0,
    };
    px(f32::min(beside_ring, (viewport_h - 240.0).max(16.0)))
}

pub(crate) fn render_quota_card(
    brand: HarnessBrand,
    state: &Entity<WorkbenchState>,
    on_close: CloseCard,
    cx: &App,
) -> AnyElement {
    let snap = state.read(cx);
    let view = build_provider_quota_view(
        brand,
        &snap.harnesses,
        snap.provider_usage.as_ref(),
        now_millis(),
    );
    render_provider_usage_popover(&view, state, Some(on_close), snap.palette())
}

pub(crate) fn probe_quota(brand: HarnessBrand, state: &WorkbenchState) {
    if let Some(harness) = state.harnesses.iter().find(|h| h.brand == Some(brand)) {
        state
            .runtime
            .spawn_quota_probe_with_trigger(QuotaProbeTrigger::OnDemand {
                harness_id: harness.id.clone(),
            });
    }
}

pub(crate) fn render_quota_ring(
    brand: HarnessBrand,
    harnesses: &[HarnessDefinition],
    usage: Option<&ProviderUsageSummaryDto>,
    now_ms: i64,
    active: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    let view = build_provider_quota_view(brand, harnesses, usage, now_ms);
    let tag = match brand {
        HarnessBrand::Codex => "codex",
        HarnessBrand::Claude => "claude",
        HarnessBrand::Antigravity => "antigravity",
        _ => "other",
    };
    let logo_tint = brand_color(Some(brand), &palette);
    let track_color: Hsla = if palette.is_dark {
        hsla(0.0, 0.0, 1.0, 0.20)
    } else {
        hsla(240.0 / 360.0, 0.05, 0.18, 0.22)
    };
    let ok_stroke: Hsla = if palette.is_dark {
        rgb(0xe4e4e7).into()
    } else {
        rgb(0x27272a).into()
    };
    let top_layer = view.five_hr_used.filter(|&u| u < 100).map(|u| {
        let color = if 100u8.saturating_sub(u) <= 20 {
            palette.warning
        } else {
            ok_stroke
        };
        (split_ring_top_svg_path(u), color)
    });
    let bot_layer = view.weekly_used.filter(|&u| u < 100).map(|u| {
        let color = if 100u8.saturating_sub(u) <= 20 {
            palette.warning
        } else {
            ok_stroke
        };
        (split_ring_bot_svg_path(u), color)
    });

    div()
        .id(SharedString::from(format!("rail-quota-{tag}")))
        .size(px(30.0))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(active, |d| d.bg(palette.row_hover))
        .hover(move |s| s.bg(palette.row_hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .relative()
                .size(px(26.0))
                .flex()
                .items_center()
                .justify_center()
                .child(
                    svg()
                        .path(split_ring_track_svg_path())
                        .size(px(26.0))
                        .text_color(track_color),
                )
                .when_some(top_layer, |d, (path, color)| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(svg().path(path).size(px(26.0)).text_color(color)),
                    )
                })
                .when_some(bot_layer, |d, (path, color)| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .child(svg().path(path).size(px(26.0)).text_color(color)),
                    )
                })
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(!view.available, |d| d.opacity(0.62))
                        .child(harness_brand_icon(Some(brand), 13.0, logo_tint)),
                ),
        )
}
