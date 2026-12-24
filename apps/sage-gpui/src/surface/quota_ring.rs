use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Div, Entity, Hsla, InteractiveElement as _, MouseButton,
    ParentElement as _, Pixels, SharedString, Stateful, Styled as _, Window, div, hsla,
    prelude::FluentBuilder as _, px, rgb, svg, transparent_black,
};
use gpui_component::{h_flex, v_flex};
use sage_acp_service::QuotaProbeTrigger;
use sage_core::time::now_millis;
use sage_domain::harness::HarnessBrand;

use super::usage_popover::{
    ProviderQuotaView, build_provider_quota_view, render_provider_usage_popover,
};
use crate::agent::brand_color;
use crate::popover::{PopoverDismissRegistry, render_anchored_popover};
use crate::state::WorkbenchState;
use crate::theme::{
    SagePalette, harness_brand_icon, split_ring_bot_svg_path, split_ring_top_svg_path,
    split_ring_track_svg_path,
};
use crate::ui::Labeled as _;

const LOW_QUOTA_PCT: u8 = 20;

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
    let view = cx.weak_entity();
    let close = move |cx: &mut App| {
        view.update(cx, |this, cx| {
            let was_open = open(this).take().is_some();
            if was_open {
                cx.notify();
            }
            was_open
        })
        .unwrap_or(false)
    };
    let close_card = close.clone();
    let on_close = Rc::new(move |cx: &mut App| {
        close_card(cx);
    });
    let snap = state.read(cx);
    let quota = provider_quota(brand, snap);
    let card = render_provider_usage_popover(&quota, state, Some(on_close), snap.palette());
    render_anchored_popover(usage_card_id(brand), anchor, card, close, cx)
}

pub(crate) fn provider_quota(brand: HarnessBrand, state: &WorkbenchState) -> ProviderQuotaView {
    build_provider_quota_view(
        brand,
        &state.harnesses,
        state.provider_usage.as_ref(),
        now_millis(),
    )
}

fn probe_quota(brand: HarnessBrand, state: &WorkbenchState) {
    if let Some(harness) = state.harnesses.iter().find(|h| h.brand == Some(brand)) {
        state
            .runtime
            .spawn_quota_probe_with_trigger(QuotaProbeTrigger::OnDemand {
                harness_id: harness.id.clone(),
            });
    }
}

fn numbers_beside_ring(view: &ProviderQuotaView, palette: SagePalette) -> Div {
    let windows = [("5h", view.five_hr_used), ("7d", view.weekly_used)];
    let mut lines = windows
        .into_iter()
        .filter_map(|(window, used)| Some((window, 100u8.saturating_sub(used?))))
        .peekable();
    let no_numbers = lines.peek().is_none();
    v_flex()
        .text_size(px(10.5))
        .line_height(px(14.0))
        .text_color(palette.text_muted)
        .children(lines.map(|(window, left)| {
            let color = if left <= LOW_QUOTA_PCT {
                palette.warning
            } else {
                palette.text_primary
            };
            h_flex()
                .gap(px(3.0))
                .child(window)
                .child(div().text_color(color).child(format!("{left}%")))
        }))
        .when(no_numbers, |lines| lines.child(view.display_name))
}

pub(crate) fn render_quota_ring(
    view: &ProviderQuotaView,
    with_numbers: bool,
    active: bool,
    palette: SagePalette,
) -> Stateful<Div> {
    let brand = view.brand;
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
        let color = if 100u8.saturating_sub(u) <= LOW_QUOTA_PCT {
            palette.warning
        } else {
            ok_stroke
        };
        (split_ring_top_svg_path(u), color)
    });
    let bot_layer = view.weekly_used.filter(|&u| u < 100).map(|u| {
        let color = if 100u8.saturating_sub(u) <= LOW_QUOTA_PCT {
            palette.warning
        } else {
            ok_stroke
        };
        (split_ring_bot_svg_path(u), color)
    });

    div()
        .id(SharedString::from(format!("rail-quota-{tag}")))
        .labeled(format!("{brand:?} usage"))
        .tab_index(0)
        .border_1()
        .border_color(transparent_black())
        .focus_visible(move |ring| ring.border_color(palette.accent))
        .flex()
        .items_center()
        .justify_center()
        .map(|ring| {
            if with_numbers {
                ring.h(px(34.0)).px(px(3.0)).gap(px(4.0)).rounded(px(8.0))
            } else {
                ring.size(px(30.0)).rounded_full()
            }
        })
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
        .when(with_numbers, |ring| {
            ring.child(numbers_beside_ring(view, palette))
        })
}
