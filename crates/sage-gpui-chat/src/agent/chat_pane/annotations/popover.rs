use gpui::{
    AnyElement, App, Bounds, ClickEvent, Div, FontWeight, Hsla, InteractiveElement as _,
    IntoElement as _, MouseButton, ParentElement as _, Pixels, Point, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::{Icon, IconName, h_flex};

use sage_gpui_core::popover::{ClampedPopoverPos, PopoverPlacement, clamp_popover_rect};
use sage_gpui_core::theme::{SagePalette, ui_px};

const PILL_SIZE: (f32, f32) = (252.0, 36.0);
const EDGE_MARGIN: f32 = 8.0;

fn painted_size(pane: Bounds<Pixels>) -> Option<(f32, f32)> {
    let (width, height) = (f32::from(pane.size.width), f32::from(pane.size.height));
    (width > 20.0 && height > 20.0).then_some((width, height))
}

pub fn pane_size(pane: Bounds<Pixels>) -> (f32, f32) {
    painted_size(pane).unwrap_or((640.0, 480.0))
}

pub fn point_in_pane(at: Point<Pixels>, pane: Bounds<Pixels>) -> (f32, f32) {
    painted_size(pane).map_or((260.0, 80.0), |_| {
        let at = at - pane.origin;
        (f32::from(at.x), f32::from(at.y))
    })
}

pub(super) fn place_over_text(
    (x, y): (f32, f32),
    (width, height): (f32, f32),
    (viewport_w, viewport_h): (f32, f32),
) -> ClampedPopoverPos {
    clamp_popover_rect(PopoverPlacement {
        anchor: sage_gpui_core::popover::PopoverAnchor::Button {
            left: x,
            top: y,
            right: x,
            bottom: y,
        },
        width,
        height,
        viewport_w,
        viewport_h,
        container_origin: (0.0, 0.0),
        min_left: EDGE_MARGIN,
        prefer_below: false,
        center_horizontally: true,
        gap_above: 10.0,
        gap_below: 12.0,
    })
}

fn pill_button(
    id: String,
    (icon, icon_color): (IconName, Hsla),
    label: &'static str,
    color: Hsla,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let selector = id.clone();
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .h(px(28.0))
        .px(px(9.0))
        .gap(px(5.0))
        .rounded_full()
        .cursor_pointer()
        .text_size(ui_px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .on_click(move |event, window, cx| {
            cx.stop_propagation();
            on_click(event, window, cx);
        })
        .child(Icon::new(icon).size(px(12.0)).text_color(icon_color))
        .child(label)
}

pub fn render_selection_popover(
    id_prefix: &str,
    at: (f32, f32),
    viewport: (f32, f32),
    p: &SagePalette,
    on_comment: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_ask_sage: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_copy: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (pos, hover) = (place_over_text(at, PILL_SIZE, viewport), p.row_hover);
    let id = |name: &str| format!("{id_prefix}-sel-{name}");
    let line = || div().w(px(1.0)).h(px(14.0)).bg(p.hairline_strong);
    let comment_icon = (IconName::Plus, p.accent_text);
    let copy_icon = (IconName::Copy, p.text_secondary);
    let ask_icon = (IconName::ArrowUp, p.accent);
    h_flex()
        .id(SharedString::from(id("popover")))
        .absolute()
        .left(px(pos.left))
        .top(px(pos.top))
        .h(px(PILL_SIZE.1))
        .px(px(4.0))
        .gap(px(3.0))
        .rounded_full()
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            pill_button(
                id("comment"),
                comment_icon,
                "Comment",
                p.accent_text,
                on_comment,
            )
            .font_weight(FontWeight::SEMIBOLD)
            .bg(p.accent_surface)
            .hover(|s| s.opacity(0.9)),
        )
        .child(line())
        .child(
            pill_button(
                id("ask-sage"),
                ask_icon,
                "Ask Sage",
                p.text_primary,
                on_ask_sage,
            )
            .hover(move |s| s.bg(hover)),
        )
        .child(line())
        .child(
            pill_button(id("copy"), copy_icon, "Copy", p.text_secondary, on_copy)
                .px(px(8.0))
                .gap(px(4.0))
                .hover(move |s| s.bg(hover)),
        )
        .into_any_element()
}
