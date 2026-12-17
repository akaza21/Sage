//! Live GPU PNG preview surface (click, scroll, DOM Annotate), idle, and loading renderers.

use gpui::{
    AnyElement, Bounds, Context, ElementInputHandler, ImageSource, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, ScrollDelta, ScrollEvent, StatefulInteractiveElement as _, Styled, Window, canvas, div,
    img, prelude::FluentBuilder as _, px,
};
use gpui_component::{scroll::ScrollableElement as _, v_flex};

use crate::theme::SagePalette;

use super::preview_fallback::render_browser_error_page;
use super::{BrowserPane, EngineSurface, LiveFrame};

pub(super) fn render_preview_surface(
    pane: &BrowserPane,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let content = match &pane.surface {
        EngineSurface::Idle => super::ntp::render_ntp(pane, p, cx),
        EngineSurface::BlankPage => div()
            .id("browser-blank-loading")
            .debug_selector(|| "browser-blank-loading".into())
            .flex_1()
            .size_full()
            .bg(p.window)
            .into_any_element(),
        EngineSurface::Live(frame) => render_live_frame(pane, frame, p, cx),
        EngineSurface::Error(err) => render_browser_error_page(err, p, cx),
    };

    if let Some(max_w) = pane.viewport.max_width_px(pane.rotated) {
        let emulated = v_flex()
            .w_full()
            .max_w(px(max_w))
            .mx_auto()
            .when(matches!(pane.surface, EngineSurface::Live(_)), |el| {
                el.flex_1().min_h(px(320.0))
            })
            .rounded(px(10.0))
            .bg(p.subcard)
            .border_1()
            .border_color(p.hairline)
            .overflow_hidden()
            .child(content);
        return v_flex()
            .id("browser-preview-scroll")
            .flex_1()
            .min_h_0()
            .p_3()
            .overflow_y_scrollbar()
            .child(emulated)
            .into_any_element();
    }

    let surface_bounds = pane.surface_bounds.clone();
    let measured_layout = pane.measured_layout.clone();
    let entity = cx.entity();
    let base = v_flex()
        .id("browser-preview-scroll")
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .bg(p.window)
        .child(
            canvas(
                move |bounds, window, cx| {
                    surface_bounds.set(Some(bounds));
                    notify_bounds_change(bounds, window, &measured_layout, &entity, cx);
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        );
    if matches!(pane.surface, EngineSurface::Live(_)) {
        base.child(content).into_any_element()
    } else {
        base.overflow_y_scrollbar()
            .child(content)
            .into_any_element()
    }
}

fn render_live_frame(
    pane: &BrowserPane,
    frame: &LiveFrame,
    p: SagePalette,
    cx: &mut Context<BrowserPane>,
) -> AnyElement {
    let bounds_cell = pane.frame_bounds.clone();
    let measured_layout = pane.measured_layout.clone();
    let preview_focus = pane.preview_focus.clone();
    let entity = cx.entity();
    let prepaint_entity = entity.clone();
    let (vw, vh) = (frame.viewport_width, frame.viewport_height);
    let draw_w = frame.draw_width.max(1.0);
    let draw_h = frame.draw_height.max(1.0);
    let commenting = pane.comment_mode;

    v_flex()
        .flex_1()
        .min_h(px(280.0))
        .w_full()
        .child(
            div()
                .id("browser-live-frame")
                .debug_selector(|| "browser-live-frame".into())
                .track_focus(&pane.preview_focus)
                .key_context(super::keys::BROWSER_PAGE_KEY_CONTEXT)
                .relative()
                .flex_1()
                .min_h(px(260.0))
                .w_full()
                .bg(p.window)
                .overflow_hidden()
                .when(commenting, |d| d.cursor_crosshair())
                .when(!commenting, |d| d.cursor_pointer())
                .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                    if !*hovered && this.annotation.hover_css_rect.take().is_some() {
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        this.last_click_pos = Some(ev.position);
                        let Some((x, y, lx, ly)) = prepare_mouse_hit(
                            this,
                            ev.position,
                            (draw_w, draw_h),
                            (vw, vh),
                            window,
                            cx,
                        ) else {
                            return;
                        };
                        if this.comment_mode {
                            this.comment_drag = Some(super::comment::CommentDrag {
                                start_css: (x, y),
                                cur_css: (x, y),
                                start_local: (lx, ly),
                                cur_local: (lx, ly),
                            });
                            cx.notify();
                        } else if ev.modifiers.control || ev.modifiers.platform {
                            this.dispatch_open_link_at(x, y, cx);
                        } else {
                            this.dispatch_click(x, y, cx);
                        }
                    }),
                )
                .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                    if !this.comment_mode {
                        return;
                    }
                    if let Some(bounds) = this.frame_bounds.get()
                        && let Some((x, y)) =
                            map_point_to_viewport(ev.position, bounds, draw_w, draw_h, vw, vh)
                    {
                        if let Some(drag) = &mut this.comment_drag {
                            let lx = f32::from(ev.position.x - bounds.origin.x);
                            let ly = f32::from(ev.position.y - bounds.origin.y);
                            drag.cur_css = (x, y);
                            drag.cur_local = (lx, ly);
                            cx.notify();
                        } else {
                            this.dispatch_comment_hover(x, y);
                        }
                    }
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseUpEvent, _, cx| {
                        this.annotation.bar_drag_start = None;
                        let Some(mut drag) = this.comment_drag.take() else {
                            return;
                        };
                        if let Some(bounds) = this.frame_bounds.get()
                            && let Some((x, y)) =
                                map_point_to_viewport(ev.position, bounds, draw_w, draw_h, vw, vh)
                        {
                            drag.cur_css = (x, y);
                            drag.cur_local = (
                                f32::from(ev.position.x - bounds.origin.x),
                                f32::from(ev.position.y - bounds.origin.y),
                            );
                        }
                        let (_, _, w, h) = drag.css_rect();
                        if w >= 8.0 && h >= 8.0 {
                            this.dispatch_comment_pick_area(drag, cx);
                        } else {
                            this.dispatch_comment_pick_element(drag.cur_css.0, drag.cur_css.1, cx);
                        }
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| {
                        this.annotation.bar_drag_start = None;
                        this.comment_drag = None;
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        if let Some((x, y, lx, ly)) = prepare_mouse_hit(
                            this,
                            ev.position,
                            (draw_w, draw_h),
                            (vw, vh),
                            window,
                            cx,
                        ) {
                            cx.stop_propagation();
                            this.request_page_context_menu(x, y, (lx, ly), cx);
                        }
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                        if let Some((x, y, _, _)) = prepare_mouse_hit(
                            this,
                            ev.position,
                            (draw_w, draw_h),
                            (vw, vh),
                            window,
                            cx,
                        ) {
                            this.dispatch_open_link_at(x, y, cx);
                        }
                    }),
                )
                .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                    let mods = ev.keystroke.modifiers;
                    let is_control_nav = matches!(
                        ev.keystroke.key.as_str(),
                        "enter"
                            | "backspace"
                            | "tab"
                            | "escape"
                            | "delete"
                            | "left"
                            | "right"
                            | "up"
                            | "down"
                            | "home"
                            | "end"
                            | "pageup"
                            | "pagedown"
                    );
                    if !is_control_nav
                        && (ev.prefer_character_input || ev.keystroke.key.is_empty())
                        && !mods.control
                        && !mods.alt
                        && !mods.platform
                    {
                        return;
                    }
                    if this.dispatch_key(ev, cx) {
                        cx.stop_propagation();
                    }
                }))
                .on_scroll(cx.listener(move |this, ev: &ScrollEvent, _, cx| {
                    this.annotation.hover_css_rect = None;
                    let (dx, dy) = match ev.delta {
                        ScrollDelta::Lines(pt) => {
                            (f64::from(-pt.x * 60.0), f64::from(-pt.y * 60.0))
                        }
                        ScrollDelta::Pixels(pt) => {
                            (f64::from(-f32::from(pt.x)), f64::from(-f32::from(pt.y)))
                        }
                    };
                    if dx.abs() >= 1.0 || dy.abs() >= 1.0 {
                        let (x, y) = this
                            .frame_bounds
                            .get()
                            .and_then(|b| {
                                map_point_to_viewport(ev.position, b, draw_w, draw_h, vw, vh)
                            })
                            .unwrap_or((f64::from(vw) * 0.5, f64::from(vh) * 0.5));
                        this.dispatch_scroll(x, y, dx, dy, cx);
                    }
                }))
                .child(
                    canvas(
                        move |bounds, window, cx| {
                            bounds_cell.set(Some(bounds));
                            notify_bounds_change(
                                bounds,
                                window,
                                &measured_layout,
                                &prepaint_entity,
                                cx,
                            );
                        },
                        move |bounds, _, window, cx| {
                            window.handle_input(
                                &preview_focus,
                                ElementInputHandler::new(bounds, entity.clone()),
                                cx,
                            );
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(
                    img(ImageSource::Render(frame.image.clone()))
                        .id("browser-live-img")
                        .debug_selector(|| "browser-live-img".into())
                        .w(px(draw_w))
                        .h(px(draw_h))
                        .flex_shrink_0(),
                )
                .when_some(pane.comment_drag, |el, drag| {
                    el.child(super::comment_ui::render_comment_drag_rect(drag))
                })
                .children(super::comment_ui::render_annotation_overlays(
                    pane,
                    super::comment_ui::OverlayViewport {
                        draw_w,
                        draw_h,
                        vw,
                        vh,
                        scroll: frame.scroll_offset,
                    },
                    p,
                    cx,
                ))
                .when_some(pane.ime_marked_text.clone(), |el, marked| {
                    el.child(super::preview_fallback::render_ime_composition_pill(
                        marked,
                        pane.last_click_pos,
                        pane.frame_bounds.get(),
                        p,
                    ))
                }),
        )
        .into_any_element()
}

type MeasuredLayoutCell = std::rc::Rc<std::cell::Cell<Option<(u32, u32, u32)>>>;

fn notify_bounds_change(
    bounds: Bounds<Pixels>,
    window: &mut Window,
    measured_layout: &MeasuredLayoutCell,
    entity: &gpui::Entity<BrowserPane>,
    cx: &mut gpui::App,
) {
    let w = f32::from(bounds.size.width).round().max(0.0) as u32;
    let h = f32::from(bounds.size.height).round().max(0.0) as u32;
    let scale_x100 = (window.scale_factor() * 100.0).round().max(100.0) as u32;
    if w < 160 || h < 160 {
        return;
    }
    let key = (w, h, scale_x100);
    if measured_layout.get() != Some(key) {
        measured_layout.set(Some(key));
        let ent = entity.clone();
        let scale = f64::from(scale_x100) / 100.0;
        window.defer(cx, move |_, cx| {
            ent.update(cx, |pane, cx| pane.on_measured_bounds_changed(scale, cx));
        });
    }
}

fn prepare_mouse_hit(
    this: &mut BrowserPane,
    pos: Point<Pixels>,
    draw: (f32, f32),
    vp: (u32, u32),
    window: &mut Window,
    cx: &mut Context<BrowserPane>,
) -> Option<(f64, f64, f32, f32)> {
    this.menu_open = false;
    window.focus(&this.preview_focus, cx);
    let bounds = this.frame_bounds.get()?;
    let (x, y) = map_point_to_viewport(pos, bounds, draw.0, draw.1, vp.0, vp.1)?;
    Some((
        x,
        y,
        f32::from(pos.x - bounds.origin.x),
        f32::from(pos.y - bounds.origin.y),
    ))
}

fn map_point_to_viewport(
    pos: Point<Pixels>,
    bounds: Bounds<Pixels>,
    draw_w: f32,
    draw_h: f32,
    vw: u32,
    vh: u32,
) -> Option<(f64, f64)> {
    if draw_w <= 1.0 || draw_h <= 1.0 || vw == 0 || vh == 0 {
        return None;
    }
    let lx = f32::from(pos.x - bounds.origin.x);
    let ly = f32::from(pos.y - bounds.origin.y);
    if lx < 0.0 || lx > draw_w || ly < 0.0 || ly > draw_h {
        return None;
    }
    Some((
        f64::from(lx / draw_w) * f64::from(vw),
        f64::from(ly / draw_h) * f64::from(vh),
    ))
}
