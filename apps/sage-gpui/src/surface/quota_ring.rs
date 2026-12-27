use gpui::{
    AnyElement, App, Context, Div, Entity, Hsla, MouseButton, Pixels, SharedString, Stateful,
    Window, div, hsla, prelude::*, px, rgb, svg, transparent_black,
};
use gpui_component::{h_flex, v_flex};
use sage_acp_service::QuotaProbeTrigger;
use sage_domain::harness::HarnessBrand;

use super::provider_usage::{ProviderUsage, provider_usage};
use super::usage_popover::{LOW_QUOTA_PCT, render_usage_popover};
use crate::agent::brand_color;
use crate::popover::{PopoverDismissRegistry, closing, render_anchored_popover};
use crate::state::WorkbenchState;
use crate::theme::{
    SagePalette, harness_brand_icon, split_ring_bot_svg_path, split_ring_top_svg_path,
    split_ring_track_svg_path, ui_px,
};
use crate::ui::Labeled as _;

pub(crate) const QUOTA_RING_BRANDS: [HarnessBrand; 3] = [
    HarnessBrand::Codex,
    HarnessBrand::Claude,
    HarnessBrand::Antigravity,
];

pub(super) fn quota_card_bottom(brand: HarnessBrand, viewport_h: f32) -> Pixels {
    let beside_ring = match brand {
        HarnessBrand::Codex => 148.0,
        HarnessBrand::Antigravity => 80.0,
        _ => 114.0,
    };
    px(f32::min(beside_ring, (viewport_h - 240.0).max(16.0)))
}

pub(crate) fn usage_card_id(brand: HarnessBrand) -> String {
    format!("surface-pop-usage-{brand:?}")
}

pub(crate) fn toggle_usage_card(
    open: &mut Option<HarnessBrand>,
    brand: HarnessBrand,
    state: &Entity<WorkbenchState>,
    window: &Window,
    cx: &mut App,
) {
    let (id, was_open) = (usage_card_id(brand), *open == Some(brand));
    let opens = PopoverDismissRegistry::should_open_on_toggle(&id, was_open, window, cx);
    *open = opens.then_some(brand);
    if opens {
        probe_quota(brand, state.read(cx));
    }
}

pub(crate) fn render_usage_card<V: 'static>(
    brand: HarnessBrand,
    state: &Entity<WorkbenchState>,
    anchor: Div,
    open: fn(&mut V) -> &mut Option<HarnessBrand>,
    cx: &mut Context<V>,
) -> AnyElement {
    let close = closing(&cx.entity(), move |view| open(view).take().is_some());
    let snap = state.read(cx);
    let usage = provider_usage(brand, snap);
    let card = render_usage_popover(&usage, state, close.clone(), snap.palette());
    render_anchored_popover(usage_card_id(brand), anchor, card, close, cx)
}

fn probe_quota(brand: HarnessBrand, state: &WorkbenchState) {
    if let Some(harness) = state.harnesses.iter().find(|h| h.brand == Some(brand)) {
        let harness_id = harness.id.clone();
        let trigger = QuotaProbeTrigger::OnDemand { harness_id };
        state.runtime.spawn_quota_probe_with_trigger(trigger);
    }
}

fn left_color(left: u8, usual: Hsla, palette: SagePalette) -> Hsla {
    if left <= LOW_QUOTA_PCT {
        palette.warning
    } else {
        usual
    }
}

fn numbers_beside_ring(usage: &ProviderUsage, palette: SagePalette) -> Div {
    let short = usage.short_used.map(|used| (used, "5h"));
    let windows = short.into_iter().chain(usage.long_used);
    let has_numbers = short.or(usage.long_used).is_some();
    v_flex()
        .text_size(ui_px(10.5))
        .line_height(ui_px(14.0))
        .text_color(palette.text_muted)
        .when(usage.stale_age.is_some(), |lines| lines.opacity(0.62))
        .children(windows.map(|(used, window)| {
            let left = 100 - used;
            let color = left_color(left, palette.text_primary, palette);
            h_flex()
                .gap(px(3.0))
                .child(window)
                .child(div().text_color(color).child(format!("{left}%")))
        }))
        .when(!has_numbers, |lines| lines.child(usage.name))
}

pub(crate) fn render_quota_ring(
    usage: &ProviderUsage,
    with_numbers: bool,
    active: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    let brand = usage.brand;
    let (track, stroke) = if palette.is_dark {
        (hsla(0.0, 0.0, 1.0, 0.20), rgb(0xe4e4e7).into())
    } else {
        (hsla(240.0 / 360.0, 0.05, 0.18, 0.22), rgb(0x27272a).into())
    };
    let arc = |used: Option<u8>, path: fn(u8) -> SharedString| {
        let used = used.filter(|used| *used < 100)?;
        Some((path(used), left_color(100 - used, stroke, palette)))
    };
    let arcs = [
        Some((split_ring_track_svg_path().into(), track)),
        arc(usage.short_used, split_ring_top_svg_path),
        arc(
            usage.long_used.map(|(used, _)| used),
            split_ring_bot_svg_path,
        ),
    ];
    let layer = || h_flex().absolute().inset_0().justify_center();
    let arcs = arcs
        .into_iter()
        .flatten()
        .map(|(path, color)| layer().child(svg().path(path).size(px(26.0)).text_color(color)));
    let logo = harness_brand_icon(Some(brand), 13.0, brand_color(Some(brand), &palette));

    h_flex()
        .id(SharedString::from(format!("rail-quota-{brand:?}")))
        .labeled(format!("{brand:?} usage"))
        .tab_index(0)
        .border_1()
        .border_color(transparent_black())
        .focus_visible(move |ring| ring.border_color(palette.accent))
        .justify_center()
        .map(|ring| {
            if with_numbers {
                ring.h(px(34.0)).px(px(3.0)).gap(px(4.0)).rounded(px(8.0))
            } else {
                ring.size(px(30.0)).rounded_full()
            }
        })
        .cursor_pointer()
        .when(active, |ring| ring.bg(palette.row_hover))
        .hover(move |ring| ring.bg(palette.row_hover))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div().relative().size(px(26.0)).children(arcs).child(
                layer()
                    .when(!usage.available, |logo| logo.opacity(0.62))
                    .child(logo),
            ),
        )
        .when(with_numbers, |ring| {
            ring.child(numbers_beside_ring(usage, palette))
        })
}
