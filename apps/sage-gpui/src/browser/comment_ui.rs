//! ChatGPT-parity annotation overlays (`N2`, `N3`, `N4`, ref `12-annotating-bar.png`):
//! thin 1 px blue hover outline, numbered page markers, and floating draggable dark pill toolbar.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder as _, px, rgb, rgba,
};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, StyledExt as _, h_flex};
use gpui_kit_assets::IconName as AssetIcon;

use crate::theme::SagePalette;

use super::BrowserPane;
use super::comment_cdp::CommentDrag;

const OUTLINE_BLUE: u32 = 0x3b82f6;
const SEND_BLUE: u32 = 0x2563eb;

pub(super) fn render_ask_harness_pill(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let commenting = pane.comment_mode;
    let ask_label = pane.ask_harness_label(cx);
    let ask_tip: SharedString = ask_label.clone().into();
    let compact = pane.measured_container_px().is_some_and(|(w, _)| w < 520.0);
    let blue: gpui::Hsla = rgb(OUTLINE_BLUE).into();
    h_flex()
        .id("browser-comment-toggle")
        .debug_selector(|| "browser-comment-toggle".into())
        .h(px(28.0))
        .px(px(if compact { 6.0 } else { 9.0 }))
        .gap(px(5.0))
        .flex_shrink_0()
        .rounded_full()
        .border_1()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(commenting, |d| d.bg(rgba(0x3b82f638)).border_color(blue))
        .when(!commenting, |d| {
            d.bg(p.composer)
                .border_color(p.hairline_strong)
                .hover(|h| h.bg(p.row_hover))
        })
        .tooltip(move |win, cx| Tooltip::new(ask_tip.clone()).build(win, cx))
        .on_click(cx.listener(|this, _, window, cx| {
            this.toggle_comment_mode(window, cx);
        }))
        .child(
            Icon::new(AssetIcon::MessageSquare)
                .size(px(13.0))
                .text_color(if commenting { blue } else { p.text_secondary }),
        )
        .when(!compact, |d| {
            d.child(
                div()
                    .text_size(px(12.0))
                    .font_medium()
                    .text_color(if commenting { blue } else { p.text_primary })
                    .child(ask_label),
            )
        })
        .into_any_element()
}

pub(super) fn render_comment_drag_rect(drag: CommentDrag) -> AnyElement {
    let (x, y, w, h) = drag.local_rect();
    div()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(w.max(1.0)))
        .h(px(h.max(1.0)))
        .bg(rgba(0x3b82f624))
        .border_1()
        .border_color(rgb(OUTLINE_BLUE))
        .into_any_element()
}

pub(super) struct OverlayViewport {
    pub draw_w: f32,
    pub draw_h: f32,
    pub vw: u32,
    pub vh: u32,
    pub scroll: Option<(f64, f64)>,
}

/// Renders hover outline (`N2`), numbered page markers (`N3`), and floating draggable toolbar (`N4`).
pub(super) fn render_annotation_overlays(
    pane: &BrowserPane,
    ov: OverlayViewport,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let sx = ov.draw_w / ov.vw.max(1) as f32;
    let sy = ov.draw_h / ov.vh.max(1) as f32;

    if pane.comment_mode
        && let Some((rx, ry, rw, rh)) = pane.annotation.hover_css_rect
    {
        out.push(
            div()
                .id("browser-annotation-hover")
                .debug_selector(|| "browser-annotation-hover".into())
                .absolute()
                .left(px((rx as f32 * sx).max(0.0)))
                .top(px((ry as f32 * sy).max(0.0)))
                .w(px((rw as f32 * sx).max(2.0)))
                .h(px((rh as f32 * sy).max(2.0)))
                .border_1()
                .border_color(rgb(OUTLINE_BLUE))
                .into_any_element(),
        );
    }

    if pane.comment_mode
        && !pane.annotation.markers_hidden
        && let Some((scroll_x, scroll_y)) = ov.scroll
    {
        let (vp_w, vp_h) = (f64::from(ov.vw.max(1)), f64::from(ov.vh.max(1)));
        for mark in &pane.annotation.marks {
            let rx = mark.doc_rect.0 - scroll_x;
            let ry = mark.doc_rect.1 - scroll_y;
            let (rw, rh) = (mark.doc_rect.2, mark.doc_rect.3);
            if rx + rw <= 0.0 || ry + rh <= 0.0 || rx >= vp_w || ry >= vp_h {
                continue;
            }
            let lx = rx as f32 * sx;
            let ly = ry as f32 * sy;
            let lw = (rw as f32 * sx).max(8.0);
            let lh = (rh as f32 * sy).max(8.0);
            let bx = (lx - 9.0).clamp(2.0, (ov.draw_w - 20.0).max(2.0)) - lx;
            let by = (ly - 9.0).clamp(2.0, (ov.draw_h - 20.0).max(2.0)) - ly;
            let ord = mark.ordinal;
            let selected = pane.annotation.selected_ordinal == Some(ord);
            let suffix = if selected { "-selected" } else { "" };
            let badge_id = format!("browser-annotation-badge-{ord}");
            out.push(
                div()
                    .id(SharedString::from(format!("browser-annotation-mark-{ord}")))
                    .debug_selector(move || format!("browser-annotation-mark-{ord}"))
                    .absolute()
                    .left(px(lx))
                    .top(px(ly))
                    .w(px(lw))
                    .h(px(lh))
                    .border_1()
                    .border_color(rgb(if selected { SEND_BLUE } else { OUTLINE_BLUE }))
                    .child(
                        div()
                            .id(SharedString::from(badge_id))
                            .debug_selector(move || {
                                format!("browser-annotation-badge-{ord}{suffix}")
                            })
                            .absolute()
                            .top(px(by))
                            .left(px(bx))
                            .size(px(18.0))
                            .rounded_full()
                            .bg(rgb(SEND_BLUE))
                            .when(selected, |d| d.border_1().border_color(gpui::white()))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.annotation.selected_ordinal = Some(ord);
                                    cx.stop_propagation();
                                    cx.notify();
                                }),
                            )
                            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(10.5))
                            .font_semibold()
                            .text_color(gpui::white())
                            .child(ord.to_string()),
                    )
                    .into_any_element(),
            );
        }
    }

    if pane.comment_mode {
        out.push(render_floating_toolbar(pane, ov.draw_w, ov.draw_h, p, cx));
    }
    out
}

fn bar_icon_btn(
    id: &'static str,
    tip: &'static str,
    active: bool,
    enabled: bool,
    icon: Icon,
    color: impl Into<gpui::Hsla>,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .role(gpui::Role::Button)
        .aria_label(tip)
        .size(px(26.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .justify_center()
        .when(active, |d| d.bg(rgba(0x3b82f633)))
        .when(enabled, |d| {
            d.cursor_pointer().hover(|h| h.bg(rgba(0xffffff1a)))
        })
        .tooltip(move |win, cx| Tooltip::new(tip).build(win, cx))
        .child(icon.size(px(13.5)).text_color(color.into()))
}

fn render_floating_toolbar(
    pane: &BrowserPane,
    draw_w: f32,
    draw_h: f32,
    _p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let count = pane.annotation.marks.len();
    let status = if count == 0 {
        "Annotating".to_owned()
    } else {
        format!("Annotating · {count}")
    };
    let send_tip: SharedString = if count == 1 {
        "Send 1 pending annotation".into()
    } else {
        format!("Send {count} pending annotations").into()
    };
    let bar_w = 344.0_f32;
    let base_left = ((draw_w - bar_w) * 0.5).max(8.0);
    let base_top = (draw_h - 52.0).max(8.0);
    let (ox, oy) = pane.annotation.bar_offset;
    let left = (base_left + ox).clamp(8.0, (draw_w - bar_w - 8.0).max(8.0));
    let top = (base_top + oy).clamp(8.0, (draw_h - 46.0).max(8.0));

    let fg = rgb(0xf4f4f5);
    let muted = rgb(0xa1a1aa);
    let dim = rgb(0x52525b);

    h_flex()
        .id("browser-annotation-bar")
        .debug_selector(|| "browser-annotation-bar".into())
        .absolute()
        .left(px(left))
        .top(px(top))
        .h(px(36.0))
        .px(px(8.0))
        .gap(px(5.0))
        .items_center()
        .rounded_full()
        .bg(rgb(0x1e1e20))
        .border_1()
        .border_color(rgba(0xffffff22))
        .shadow_md()
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            if *hovered && this.annotation.hover_css_rect.take().is_some() {
                cx.notify();
            }
        }))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
            cx.stop_propagation();
            let cleared = this.annotation.hover_css_rect.take().is_some();
            if let Some((start_pos, start_off)) = this.annotation.bar_drag_start {
                let dx = f32::from(ev.position.x - start_pos.x);
                let dy = f32::from(ev.position.y - start_pos.y);
                this.annotation.bar_offset = (start_off.0 + dx, start_off.1 + dy);
                cx.notify();
            } else if cleared {
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, _, _| this.annotation.bar_drag_start = None),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _, _, _| this.annotation.bar_drag_start = None),
        )
        .child(
            div()
                .id("browser-annotation-drag")
                .debug_selector(|| "browser-annotation-drag".into())
                .px(px(3.0))
                .py(px(4.0))
                .cursor_grab()
                .tooltip(|win, cx| Tooltip::new("Move toolbar").build(win, cx))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                        this.annotation.bar_drag_start =
                            Some((ev.position, this.annotation.bar_offset));
                        cx.stop_propagation();
                    }),
                )
                .child(div().text_size(px(12.0)).text_color(muted).child("⋮⋮")),
        )
        .child(
            div()
                .px(px(4.0))
                .text_size(px(12.0))
                .font_medium()
                .text_color(fg)
                .child(status),
        )
        .child(div().w(px(1.0)).h(px(16.0)).bg(rgba(0xffffff22)))
        .child(
            bar_icon_btn(
                "browser-annotation-screenshot",
                "Take a screenshot",
                pane.annotation.area_capture_armed,
                true,
                Icon::new(AssetIcon::Images),
                if pane.annotation.area_capture_armed {
                    rgb(OUTLINE_BLUE)
                } else {
                    fg
                },
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.annotation.area_capture_armed = !this.annotation.area_capture_armed;
                this.comment_mode = true;
                cx.notify();
            })),
        )
        .child(
            bar_icon_btn(
                "browser-annotation-hide",
                if pane.annotation.markers_hidden {
                    "Show markers"
                } else {
                    "Hide markers"
                },
                pane.annotation.markers_hidden,
                true,
                if pane.annotation.markers_hidden {
                    Icon::new(IconName::EyeOff)
                } else {
                    Icon::new(AssetIcon::Eye)
                },
                if pane.annotation.markers_hidden {
                    rgb(OUTLINE_BLUE)
                } else {
                    fg
                },
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.annotation.markers_hidden = !this.annotation.markers_hidden;
                cx.notify();
            })),
        )
        .child(
            bar_icon_btn(
                "browser-annotation-discard",
                "Discard annotations",
                false,
                count > 0,
                Icon::new(IconName::Delete),
                if count > 0 { fg } else { dim },
            )
            .when(count > 0, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.discard_annotations(cx)))
            }),
        )
        .child(
            div()
                .id("browser-annotation-send")
                .debug_selector(|| "browser-annotation-send".into())
                .h(px(24.0))
                .px(px(11.0))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .font_medium()
                .bg(if count > 0 {
                    rgb(SEND_BLUE)
                } else {
                    rgba(0x2563eb55)
                })
                .text_color(if count > 0 {
                    gpui::white()
                } else {
                    muted.into()
                })
                .tooltip(move |win, cx| Tooltip::new(send_tip.clone()).build(win, cx))
                .when(count > 0, |d| {
                    d.cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.send_pending_annotations(window, cx);
                        }))
                })
                .child("Send"),
        )
        .child(
            bar_icon_btn(
                "browser-annotation-exit",
                "Exit annotation mode",
                false,
                true,
                Icon::new(IconName::Close),
                muted,
            )
            .on_click(cx.listener(|this, _, _, cx| this.exit_comment_mode(cx))),
        )
        .into_any_element()
}
