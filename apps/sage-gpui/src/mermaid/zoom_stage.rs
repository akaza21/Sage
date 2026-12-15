//! Shared interactive zoom/pan GPUI viewport stage (`Ctrl+Wheel`, drag-to-pan, double-click Fit)
//! reused identically by `DiagramCanvas`, `Lightbox`, and `ImageViewer`.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Entity, ImageSource, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, ObjectFit, ParentElement as _, Pixels,
    ScrollEvent, SharedString, Styled as _, StyledImage as _, div, img,
    prelude::FluentBuilder as _, px,
};

use super::normalize::compute_diagram_display_layout;
use super::raster::CachedDiagram;
use super::svg_safe::MAX_DISPLAY_H;
use super::zoom_pan::{
    ZoomControlsSpec, ZoomPanState, render_zoom_controls, scroll_event_zoom_lines,
};
use crate::theme::SagePalette;

const STAGE_FIT_PAD_PX: f32 = 12.0;

/// Window-scoped zoom/pan state plus measured viewport bounds for one interactive stage.
pub struct ZoomStageState {
    pub viewport: ZoomPanState,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
}

impl Default for ZoomStageState {
    fn default() -> Self {
        Self {
            viewport: ZoomPanState::fit(),
            bounds: Rc::new(Cell::new(None)),
        }
    }
}

impl ZoomStageState {
    pub fn natural_100() -> Self {
        Self {
            viewport: ZoomPanState::natural_100(),
            bounds: Rc::new(Cell::new(None)),
        }
    }
}

/// Configuration for rendering a clipped interactive zoom/pan stage.
pub struct ZoomStageOptions {
    pub id: String,
    pub fixed_height_px: Option<f32>,
    pub base_size: (f32, f32),
    pub default_viewport: (f32, f32),
    pub show_floating_controls: bool,
    pub fit_padding_px: f32,
    pub effective_scale: Option<f32>,
}

/// Renders a compact zoom control bar (`-` / `100%` / `+` / `Fit`) wired directly to `ZoomStageState`.
pub fn render_stage_zoom_controls(
    id: &str,
    stage_state: &Entity<ZoomStageState>,
    effective_scale: Option<f32>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let vp = stage_state.read(cx).viewport;
    let (v1, v2, v3, v4) = (
        stage_state.clone(),
        stage_state.clone(),
        stage_state.clone(),
        stage_state.clone(),
    );
    render_zoom_controls(
        ZoomControlsSpec {
            id,
            vp,
            effective_scale,
            palette: p,
        },
        move |cx| {
            v1.update(cx, |s, cx| {
                s.viewport.zoom_out_from(effective_scale);
                cx.notify();
            });
        },
        move |cx| {
            v2.update(cx, |s, cx| {
                s.viewport.reset_to_100();
                cx.notify();
            });
        },
        move |cx| {
            v3.update(cx, |s, cx| {
                s.viewport.zoom_in_from(effective_scale);
                cx.notify();
            });
        },
        move |cx| {
            v4.update(cx, |s, cx| {
                s.viewport.reset_fit();
                cx.notify();
            });
        },
    )
}

/// Renders an interactive zoom/pan viewport stage with `Ctrl+Wheel` zoom, clamped drag-to-pan,
/// double-click Fit reset, optional backdrop, and optional floating zoom overlay.
pub fn render_zoom_stage(
    opts: ZoomStageOptions,
    stage_state: &Entity<ZoomStageState>,
    content: AnyElement,
    backdrop: Option<AnyElement>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let (vp, bounds_cell) = {
        let st = stage_state.read(cx);
        (st.viewport, st.bounds.clone())
    };
    let (base_w, base_h) = opts.base_size;
    let (def_vw, def_vh) = opts.default_viewport;
    let (s_scroll, s_down, s_move, s_up, s_out) = (
        stage_state.clone(),
        stage_state.clone(),
        stage_state.clone(),
        stage_state.clone(),
        stage_state.clone(),
    );
    let b_scroll = bounds_cell.clone();
    let b_move = bounds_cell.clone();
    let overlay = opts.show_floating_controls.then(|| {
        let (v_out, v_100, v_in, v_fit) = (
            stage_state.clone(),
            stage_state.clone(),
            stage_state.clone(),
            stage_state.clone(),
        );
        div()
            .absolute()
            .bottom(px(8.0))
            .right(px(8.0))
            .shadow_sm()
            .child(render_zoom_controls(
                ZoomControlsSpec {
                    id: &opts.id,
                    vp,
                    effective_scale: opts.effective_scale,
                    palette: p,
                },
                move |cx| {
                    v_out.update(cx, |s, cx| {
                        s.viewport.zoom_out_from(opts.effective_scale);
                        cx.notify();
                    })
                },
                move |cx| {
                    v_100.update(cx, |s, cx| {
                        s.viewport.reset_to_100();
                        cx.notify();
                    })
                },
                move |cx| {
                    v_in.update(cx, |s, cx| {
                        s.viewport.zoom_in_from(opts.effective_scale);
                        cx.notify();
                    })
                },
                move |cx| {
                    v_fit.update(cx, |s, cx| {
                        s.viewport.reset_fit();
                        cx.notify();
                    })
                },
            ))
    });

    let stage_dbg = format!("{}-stage", opts.id);
    let stage = div()
        .id(SharedString::from(stage_dbg.clone()))
        .debug_selector(move || stage_dbg.clone())
        .relative()
        .w_full()
        .bg(p.window)
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .when_some(opts.fixed_height_px, |d, h| d.h(px(h)))
        .when(opts.fixed_height_px.is_none(), |d| {
            d.flex_1().h_full().min_h_0()
        })
        .when(vp.dragging, |d| d.cursor_grabbing())
        .when(!vp.dragging, |d| d.cursor_grab())
        .on_scroll(move |ev: &ScrollEvent, _, cx| {
            if ev.modifiers.control || ev.modifiers.platform {
                let d = scroll_event_zoom_lines(ev);
                s_scroll.update(cx, |s, cx| {
                    s.viewport.apply_wheel_zoom_from(d, opts.effective_scale);
                    cx.notify();
                });
                cx.stop_propagation();
                return;
            }
            let (vw, vh) = b_scroll
                .get()
                .map(|b| (f32::from(b.size.width), f32::from(b.size.height)))
                .unwrap_or((def_vw, def_vh));
            let (raw_dx, raw_dy) = match ev.delta {
                gpui::ScrollDelta::Lines(pt) => (pt.x * 48.0, pt.y * 48.0),
                gpui::ScrollDelta::Pixels(pt) => (f32::from(pt.x), f32::from(pt.y)),
            };
            let panned = s_scroll.update(cx, |s, cx| {
                if s.viewport.fit_mode {
                    return false;
                }
                let (cw, ch) = (base_w * s.viewport.zoom, base_h * s.viewport.zoom);
                let over_x = cw > vw + 1.0;
                let over_y = ch > vh + 1.0;
                if !over_x && !over_y {
                    return false;
                }
                let (dx, dy) = if ev.modifiers.shift || (over_x && !over_y && raw_dx.abs() < 0.5) {
                    (raw_dy + raw_dx, 0.0)
                } else {
                    (raw_dx, raw_dy)
                };
                let moved = s.viewport.pan_by(dx, dy, base_w, base_h, vw, vh);
                if moved {
                    cx.notify();
                }
                moved
            });
            if panned {
                cx.stop_propagation();
            }
        })
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
            s_down.update(cx, |s, cx| {
                if ev.click_count >= 2 {
                    s.viewport.reset_fit();
                } else {
                    s.viewport
                        .begin_drag(f32::from(ev.position.x), f32::from(ev.position.y));
                }
                cx.notify();
            });
            cx.stop_propagation();
        })
        .on_mouse_move(move |ev: &MouseMoveEvent, _, cx| {
            if ev.pressed_button == Some(MouseButton::Left) {
                let (vw, vh) = b_move
                    .get()
                    .map(|b| (f32::from(b.size.width), f32::from(b.size.height)))
                    .unwrap_or((def_vw, def_vh));
                s_move.update(cx, |s, cx| {
                    if s.viewport.dragging {
                        s.viewport.update_drag(
                            f32::from(ev.position.x),
                            f32::from(ev.position.y),
                            base_w,
                            base_h,
                            vw,
                            vh,
                        );
                        cx.notify();
                    }
                });
            }
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            s_up.update(cx, |s, cx| {
                if s.viewport.dragging {
                    s.viewport.end_drag();
                    cx.notify();
                }
            });
        })
        .on_mouse_up_out(MouseButton::Left, move |_, _, cx| {
            s_out.update(cx, |s, cx| {
                if s.viewport.dragging {
                    s.viewport.end_drag();
                    cx.notify();
                }
            });
        })
        .when_some(backdrop, |d, bg| d.child(bg))
        .child(crate::popover::bounds_tracker(bounds_cell))
        .child(
            div()
                .relative()
                .when(vp.fit_mode, |d| {
                    d.size_full()
                        .when(opts.fit_padding_px > 0.0, |d| d.p(px(opts.fit_padding_px)))
                        .flex()
                        .items_center()
                        .justify_center()
                })
                .when(!vp.fit_mode, |d| {
                    d.flex_shrink_0().left(px(vp.pan_x)).top(px(vp.pan_y))
                })
                .child(content),
        )
        .when_some(overlay, |d, ov| d.child(ov));

    stage.into_any_element()
}

/// Renders a framed interactive zoom/pan stage for an Artifact-pane diagram entry.
pub(super) fn render_diagram_zoom_stage(
    id: &str,
    canvas_h: f32,
    entry: CachedDiagram,
    stage_state: &Entity<ZoomStageState>,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let (vp, measured) = {
        let st = stage_state.read(cx);
        (st.viewport, st.bounds.get())
    };
    let (w, h) = (entry.width.max(1.0), entry.height.max(1.0));
    let max_stage_h = canvas_h.clamp(200.0, MAX_DISPLAY_H);
    let (avail_w, avail_h) = measured
        .map(|b| {
            (
                (f32::from(b.size.width) - STAGE_FIT_PAD_PX * 2.0).max(160.0),
                (max_stage_h - STAGE_FIT_PAD_PX * 2.0).max(96.0),
            )
        })
        .unwrap_or((480.0, (max_stage_h - STAGE_FIT_PAD_PX * 2.0).max(96.0)));
    let layout = compute_diagram_display_layout(w, h, avail_w, avail_h, vp.fit_mode, vp.zoom);
    let stage_h = (layout.display_height + STAGE_FIT_PAD_PX * 2.0).clamp(120.0, max_stage_h);
    let img_dbg = format!("{id}-stage-img");
    let pic = if vp.fit_mode && !layout.overflows_viewport {
        img(ImageSource::Render(entry.render_image))
            .debug_selector(move || img_dbg.clone())
            .size_full()
            .max_w(px(layout.display_width))
            .max_h(px(layout.display_height))
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    } else {
        img(ImageSource::Render(entry.render_image))
            .debug_selector(move || img_dbg.clone())
            .w(px(layout.display_width))
            .h(px(layout.display_height))
            .flex_shrink_0()
            .object_fit(ObjectFit::Contain)
            .into_any_element()
    };
    render_zoom_stage(
        ZoomStageOptions {
            id: id.to_owned(),
            fixed_height_px: Some(stage_h),
            base_size: (layout.base_width, layout.base_height),
            default_viewport: (avail_w + STAGE_FIT_PAD_PX * 2.0, stage_h),
            show_floating_controls: true,
            fit_padding_px: STAGE_FIT_PAD_PX,
            effective_scale: Some(layout.effective_scale),
        },
        stage_state,
        pic,
        None,
        p,
        cx,
    )
}
