//! Floating contextual selection popover (`Comment` | `Ask Sage` | `Copy`) anchored cleanly
//! near highlighted text in Artifact Preview or Chat Transcript, clamped within viewport bounds.

use std::rc::Rc;

use gpui::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    px,
};
use gpui_component::{Icon, IconName, h_flex};

use super::TextSelectionAnchor;
use crate::popover::{ClampedPopoverPos, PopoverAnchor, PopoverPlacement, clamp_popover_rect};
use crate::theme::SagePalette;

pub const SELECTION_POPOVER_WIDTH: f32 = 252.0;
pub const SELECTION_POPOVER_HEIGHT: f32 = 36.0;
pub const COMMENT_POPOVER_MAX_WIDTH: f32 = 336.0;
pub const COMMENT_POPOVER_HEIGHT: f32 = 104.0;
const EDGE_MARGIN_PX: f32 = 8.0;
const ANCHOR_GAP_ABOVE_PX: f32 = 10.0;
const ANCHOR_GAP_BELOW_PX: f32 = 12.0;

/// Responsive floating comment popover width: `min(336px, viewport_w - 16px)`.
pub fn comment_popover_width(viewport_w: f32) -> f32 {
    COMMENT_POPOVER_MAX_WIDTH.min((viewport_w - EDGE_MARGIN_PX * 2.0).max(160.0))
}

/// Clamps the floating comment popover directly above the highlighted anchor within the pane
/// viewport, flipping below when near the top edge.
pub fn clamp_comment_popover(
    anchor_x: f32,
    anchor_y: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> ClampedPopoverPos {
    clamp_popover_rect(PopoverPlacement {
        anchor: PopoverAnchor::Button {
            left: anchor_x,
            top: anchor_y,
            right: anchor_x,
            bottom: anchor_y,
        },
        width: comment_popover_width(viewport_w),
        height: COMMENT_POPOVER_HEIGHT,
        viewport_w,
        viewport_h,
        container_origin: (0.0, 0.0),
        min_left: EDGE_MARGIN_PX,
        prefer_below: false,
        center_horizontally: true,
        gap_above: ANCHOR_GAP_ABOVE_PX,
        gap_below: ANCHOR_GAP_BELOW_PX,
    })
}

/// Clamps the floating selection pill inside `[8px, viewport - size - 8px]`, preferring placement
/// above the highlight and flipping cleanly below if near the top edge.
pub fn clamp_selection_popover(
    anchor_x: f32,
    anchor_y: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> ClampedPopoverPos {
    clamp_popover_rect(PopoverPlacement {
        anchor: PopoverAnchor::Button {
            left: anchor_x,
            top: anchor_y,
            right: anchor_x,
            bottom: anchor_y,
        },
        width: SELECTION_POPOVER_WIDTH,
        height: SELECTION_POPOVER_HEIGHT,
        viewport_w,
        viewport_h,
        container_origin: (0.0, 0.0),
        min_left: EDGE_MARGIN_PX,
        prefer_below: false,
        center_horizontally: true,
        gap_above: ANCHOR_GAP_ABOVE_PX,
        gap_below: ANCHOR_GAP_BELOW_PX,
    })
}

pub type PopoverActionFn = Rc<dyn Fn(&mut Window, &mut App)>;

/// Click handlers invoked by the floating selection popover buttons.
pub struct SelectionPopoverCallbacks {
    pub on_comment: PopoverActionFn,
    pub on_ask_sage: PopoverActionFn,
    pub on_copy: PopoverActionFn,
}

/// Renders the crisp floating pill (`Comment` | `Ask Sage` | `Copy`) clamped inside the pane/viewport.
pub fn render_selection_popover(
    id_prefix: &str,
    anchor: &TextSelectionAnchor,
    viewport_w: f32,
    viewport_h: f32,
    copied_feedback: bool,
    palette: &SagePalette,
    callbacks: SelectionPopoverCallbacks,
) -> AnyElement {
    let pos = clamp_selection_popover(anchor.anchor_x, anchor.anchor_y, viewport_w, viewport_h);
    let hover = palette.row_hover;

    let comment_cb = Rc::clone(&callbacks.on_comment);
    let ask_cb = Rc::clone(&callbacks.on_ask_sage);
    let copy_cb = Rc::clone(&callbacks.on_copy);

    let comment_id = format!("{id_prefix}-sel-comment");
    let comment_btn = h_flex()
        .id(SharedString::from(comment_id.clone()))
        .debug_selector(move || comment_id)
        .h(px(28.0))
        .px(px(9.0))
        .gap(px(5.0))
        .rounded_full()
        .items_center()
        .cursor_pointer()
        .bg(palette.accent_surface)
        .text_color(palette.accent_text)
        .hover(move |s| s.opacity(0.9))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            (comment_cb)(window, cx);
        })
        .child(Icon::new(IconName::Plus).size(px(12.0)))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .child("Comment"),
        );

    let ask_btn = h_flex()
        .id(SharedString::from(format!("{id_prefix}-sel-ask-sage")))
        .h(px(28.0))
        .px(px(9.0))
        .gap(px(5.0))
        .rounded_full()
        .items_center()
        .cursor_pointer()
        .text_color(palette.text_primary)
        .hover(move |s| s.bg(hover))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            (ask_cb)(window, cx);
        })
        .child(
            Icon::new(IconName::ArrowUp)
                .size(px(12.0))
                .text_color(palette.accent),
        )
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .child("Ask Sage"),
        );

    let (copy_icon, copy_label, copy_color) = if copied_feedback {
        (IconName::Check, "Copied", palette.success)
    } else {
        (IconName::Copy, "Copy", palette.text_secondary)
    };
    let copy_btn = h_flex()
        .id(SharedString::from(format!("{id_prefix}-sel-copy")))
        .h(px(28.0))
        .px(px(8.0))
        .gap(px(4.0))
        .rounded_full()
        .items_center()
        .cursor_pointer()
        .text_color(copy_color)
        .hover(move |s| s.bg(hover))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            (copy_cb)(window, cx);
        })
        .child(Icon::new(copy_icon).size(px(12.0)))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .child(copy_label),
        );

    let sep = || div().w(px(1.0)).h(px(14.0)).bg(palette.hairline_strong);

    h_flex()
        .id(SharedString::from(format!("{id_prefix}-sel-popover")))
        .absolute()
        .left(px(pos.left))
        .top(px(pos.top))
        .h(px(SELECTION_POPOVER_HEIGHT))
        .px(px(4.0))
        .gap(px(3.0))
        .items_center()
        .rounded_full()
        .bg(palette.popover)
        .border_1()
        .border_color(palette.hairline_strong)
        .shadow_lg()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(comment_btn)
        .child(sep())
        .child(ask_btn)
        .child(sep())
        .child(copy_btn)
        .into_any_element()
}
