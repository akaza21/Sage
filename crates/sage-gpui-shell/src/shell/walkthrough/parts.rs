//! Reusable visual primitives for walkthrough spotlight scrim, ring, arrow, headers, and buttons.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnimationExt as _, AnyElement, App, BoxShadow, Div, FocusHandle, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, PathBuilder, Role, SharedString, SpringAnimation,
    SpringPlayback, Stateful, StatefulInteractiveElement as _, Styled as _, Window, canvas, div,
    point, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName as AssetIcon;
use sage_gpui_core::platform::TargetPlatform;
use sage_gpui_core::theme::ui_px;
use sage_gpui_core::ui::{ReadAsDisabled as _, SETTLE, words};
use sage_gpui_core::walkthrough::{
    ArrowSide, WalkthroughPalette, WalkthroughRect, WalkthroughStop,
};

const ARROW_BASE_PX: f32 = 14.0;
const ARROW_DEPTH_PX: f32 = 7.0;

pub(super) fn render_tour_header(stop: WalkthroughStop, style: WalkthroughPalette) -> Div {
    let shortcut = stop.shortcut_hint(TargetPlatform::CURRENT);
    h_flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .id("walkthrough-step-counter")
                .debug_selector(|| "walkthrough-step-counter".into())
                .px(px(8.0))
                .py(px(2.0))
                .rounded_full()
                .bg(style.badge_bg)
                .text_size(ui_px(11.0))
                .font_semibold()
                .text_color(style.badge_fg)
                .child(stop.step_counter()),
        )
        .child(
            div()
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(5.0))
                .bg(style.shortcut_bg)
                .text_size(ui_px(11.0))
                .font_medium()
                .text_color(style.shortcut_fg)
                .child(shortcut),
        )
}

pub(super) fn render_tip_header(style: WalkthroughPalette) -> Div {
    h_flex().items_center().gap(px(6.0)).child(
        h_flex()
            .id("walkthrough-tip-badge")
            .debug_selector(|| "walkthrough-tip-badge".into())
            .items_center()
            .gap(px(4.0))
            .px(px(8.0))
            .py(px(2.0))
            .rounded_full()
            .bg(style.badge_bg)
            .text_size(ui_px(11.0))
            .font_semibold()
            .text_color(style.badge_fg)
            .child(Icon::new(AssetIcon::Lightbulb).size(px(12.0)))
            .child("Tip"),
    )
}

pub(super) fn render_copy(
    title: &'static str,
    body: &'static str,
    style: WalkthroughPalette,
) -> Div {
    v_flex()
        .gap(px(4.0))
        .child(
            words(13.5, style.title_fg, title)
                .font_semibold()
                .line_height(ui_px(18.0)),
        )
        .child(words(12.5, style.body_fg, body).line_height(ui_px(18.0)))
}

pub(super) fn render_spotlight_scrim(
    spot: WalkthroughRect,
    (vw, vh): (f32, f32),
    style: WalkthroughPalette,
) -> Stateful<Div> {
    let top_h = spot.top.max(0.0);
    let bot_top = spot.bottom().clamp(0.0, vh);
    let bot_h = (vh - bot_top).max(0.0);
    let mid_h = (bot_top - top_h).max(0.0);
    let left_w = spot.left.max(0.0);
    let right_left = spot.right().clamp(0.0, vw);
    let right_w = (vw - right_left).max(0.0);

    let panel = |x: f32, y: f32, w: f32, h: f32| {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .bg(style.scrim)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    };

    div()
        .id("walkthrough-scrim")
        .debug_selector(|| "walkthrough-scrim".into())
        .absolute()
        .inset_0()
        .when(top_h > 0.0, |d| d.child(panel(0.0, 0.0, vw, top_h)))
        .when(bot_h > 0.0, |d| d.child(panel(0.0, bot_top, vw, bot_h)))
        .when(left_w > 0.0 && mid_h > 0.0, |d| {
            d.child(panel(0.0, top_h, left_w, mid_h))
        })
        .when(right_w > 0.0 && mid_h > 0.0, |d| {
            d.child(panel(right_left, top_h, right_w, mid_h))
        })
}

pub(super) fn render_spotlight_ring(
    spot: WalkthroughRect,
    drawn: Rc<Cell<WalkthroughRect>>,
    style: WalkthroughPalette,
    playback: SpringPlayback,
) -> AnyElement {
    let (cx, cy, cw, ch) = (drawn.clone(), drawn.clone(), drawn.clone(), drawn);
    div()
        .id("walkthrough-spotlight-ring")
        .debug_selector(|| "walkthrough-spotlight-ring".into())
        .absolute()
        .rounded(px(8.0))
        .border_2()
        .border_color(style.ring)
        .shadow(vec![
            BoxShadow::new(px(0.0), px(0.0), style.ring_glow)
                .blur_radius(px(12.0))
                .spread_radius(px(2.0)),
        ])
        .with_spring(
            "walkthrough-ring-x",
            SpringAnimation::new(SETTLE)
                .to(px(spot.left))
                .with_epsilon(0.1)
                .playback(playback),
            move |el, left| {
                let mut cur = cx.get();
                cur.left = f32::from(left);
                cx.set(cur);
                el.left(px(cur.left))
                    .top(px(cur.top))
                    .w(px(cur.width))
                    .h(px(cur.height))
            },
        )
        .with_spring(
            "walkthrough-ring-y",
            SpringAnimation::new(SETTLE)
                .to(px(spot.top))
                .with_epsilon(0.1)
                .playback(playback),
            move |el, top| {
                let mut cur = cy.get();
                cur.top = f32::from(top);
                cy.set(cur);
                el
            },
        )
        .with_spring(
            "walkthrough-ring-w",
            SpringAnimation::new(SETTLE)
                .to(px(spot.width))
                .with_epsilon(0.1)
                .playback(playback),
            move |el, w| {
                let mut cur = cw.get();
                cur.width = f32::from(w);
                cw.set(cur);
                el
            },
        )
        .with_spring(
            "walkthrough-ring-h",
            SpringAnimation::new(SETTLE)
                .to(px(spot.height))
                .with_epsilon(0.1)
                .playback(playback),
            move |el, h| {
                let mut cur = ch.get();
                cur.height = f32::from(h);
                ch.set(cur);
                el
            },
        )
        .into_any_element()
}

pub(super) fn render_arrow(side: ArrowSide, offset: f32, style: WalkthroughPalette) -> AnyElement {
    let half = ARROW_BASE_PX * 0.5;
    let fill = style.card_bg;
    let border = style.card_border;
    let arrow = canvas(
        |_, _, _| (),
        move |bounds, _, window: &mut Window, _: &mut App| {
            let (l, r, t, b) = (bounds.left(), bounds.right(), bounds.top(), bounds.bottom());
            let (cx, cy) = ((l + r) * 0.5, (t + b) * 0.5);
            let (p0, tip, p2) = match side {
                ArrowSide::Top => (point(l, b), point(cx, t), point(r, b)),
                ArrowSide::Bottom => (point(l, t), point(cx, b), point(r, t)),
                ArrowSide::Left => (point(r, t), point(l, cy), point(r, b)),
                ArrowSide::Right => (point(l, t), point(r, cy), point(l, b)),
            };
            let mut body = PathBuilder::fill();
            body.move_to(p0);
            body.line_to(tip);
            body.line_to(p2);
            body.close();
            if let Ok(path) = body.build() {
                window.paint_path(path, fill);
            }
            let mut edge = PathBuilder::stroke(px(1.0));
            edge.move_to(p0);
            edge.line_to(tip);
            edge.line_to(p2);
            if let Ok(path) = edge.build() {
                window.paint_path(path, border);
            }
        },
    )
    .absolute();

    match side {
        ArrowSide::Top => arrow
            .left(px(offset - half))
            .top(px(-ARROW_DEPTH_PX))
            .w(px(ARROW_BASE_PX))
            .h(px(ARROW_DEPTH_PX + 1.0)),
        ArrowSide::Bottom => arrow
            .left(px(offset - half))
            .bottom(px(-ARROW_DEPTH_PX))
            .w(px(ARROW_BASE_PX))
            .h(px(ARROW_DEPTH_PX + 1.0)),
        ArrowSide::Left => arrow
            .left(px(-ARROW_DEPTH_PX))
            .top(px(offset - half))
            .w(px(ARROW_DEPTH_PX + 1.0))
            .h(px(ARROW_BASE_PX)),
        ArrowSide::Right => arrow
            .right(px(-ARROW_DEPTH_PX))
            .top(px(offset - half))
            .w(px(ARROW_DEPTH_PX + 1.0))
            .h(px(ARROW_BASE_PX)),
    }
    .into_any_element()
}

pub(super) fn primary_action_btn(
    id: &'static str,
    label: &'static str,
    aria: impl Into<SharedString>,
    focus: &FocusHandle,
    style: WalkthroughPalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let ring = style.ring;
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(aria.into())
        .track_focus(focus)
        .h(px(28.0))
        .px(px(11.0))
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .bg(style.primary_bg)
        .border_1()
        .border_color(style.primary_bg)
        .text_size(ui_px(12.0))
        .font_medium()
        .text_color(style.primary_fg)
        .cursor_pointer()
        .hover(move |s| s.bg(style.primary_hover))
        .focus_visible(move |s| {
            s.shadow(vec![
                BoxShadow::new(px(0.0), px(0.0), ring).spread_radius(px(2.0)),
            ])
        })
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(on_click)
        .child(label)
        .into_any_element()
}

pub(super) fn secondary_action_btn(
    id: &'static str,
    label: &'static str,
    aria: &'static str,
    disabled: bool,
    focus: &FocusHandle,
    style: WalkthroughPalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let ring = style.ring;
    let fg = if disabled {
        style.disabled_fg
    } else {
        style.secondary_fg
    };
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(aria)
        .when(!disabled, |el| el.track_focus(focus))
        .h(px(28.0))
        .px(px(10.0))
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .bg(style.secondary_bg)
        .border_1()
        .border_color(style.secondary_border)
        .text_size(ui_px(12.0))
        .font_medium()
        .text_color(fg)
        .when(!disabled, |el| {
            el.cursor_pointer()
                .hover(move |s| s.bg(style.secondary_hover))
                .focus_visible(move |s| s.border_color(ring))
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(on_click)
        })
        .child(label)
        .read_as_disabled(disabled)
        .into_any_element()
}

pub(super) fn text_action_btn(
    id: &'static str,
    label: &'static str,
    aria: &'static str,
    focus: &FocusHandle,
    style: WalkthroughPalette,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let ring = style.ring;
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .role(Role::Button)
        .aria_label(aria)
        .track_focus(focus)
        .h(px(28.0))
        .px(px(8.0))
        .items_center()
        .justify_center()
        .rounded(px(7.0))
        .border_1()
        .border_color(gpui::transparent_black())
        .text_size(ui_px(12.0))
        .font_medium()
        .text_color(style.muted_fg)
        .cursor_pointer()
        .hover(move |s| s.bg(style.secondary_hover).text_color(style.title_fg))
        .focus_visible(move |s| s.border_color(ring))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(on_click)
        .child(label)
        .into_any_element()
}
