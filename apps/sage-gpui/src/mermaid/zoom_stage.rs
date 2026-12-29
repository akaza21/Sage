use std::cell::Cell;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point,
    ScrollEvent, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::h_flex;

use super::finished::DiagramId;
use super::hit_index::{DiagramHitIndex, should_show_hover_callout};
use super::normalize::STAGE_PAD_PX;
use super::stage_callout::render_hover_callout;
use super::stage_overlay::render_stage_overlay;
use super::zoom_pan::{ZOOM_STEP, ZoomPanState, artifact_stage_height, compute_artifact_open_view};
use crate::popover::{BoundsCell, bounds_tracker};
use crate::theme::{SagePalette, ui_px};
use crate::ui::picks;

#[derive(Clone, Copy)]
struct StageHover {
    index: usize,
    at: (f32, f32),
    quadrant: (bool, bool),
}

#[derive(Default, Clone, Copy)]
struct StageRoom {
    content: (f32, f32),
    fallback: (f32, f32),
    max_height: Option<f32>,
}

#[derive(Default)]
pub struct ZoomStageState {
    pub viewport: ZoomPanState,
    pub bounds: BoundsCell,
    image_bounds: BoundsCell,
    room: Cell<StageRoom>,
    stepped: Cell<bool>,
    just_focused: bool,
    hover: Option<StageHover>,
    shown: Option<DiagramId>,
    user_moved: bool,
}

impl ZoomStageState {
    pub fn natural_100() -> Self {
        Self {
            viewport: ZoomPanState::natural_100(),
            ..Self::default()
        }
    }

    pub(crate) fn take_step(&self) -> bool {
        self.stepped.take()
    }

    pub(crate) fn open_at(&mut self, viewport: ZoomPanState) {
        self.viewport = viewport;
        self.forget_pointer();
    }

    pub(super) fn show(&mut self, diagram: DiagramId, content: (f32, f32), stage: (f32, f32)) {
        if self.shown.replace(diagram) != Some(diagram) {
            if !self.user_moved {
                self.viewport = compute_artifact_open_view(content.0, content.1, stage.0, stage.1);
            }
            self.forget_pointer();
        }
    }

    fn forget_pointer(&mut self) {
        self.just_focused = false;
        self.hover = None;
    }

    fn size(&self) -> (f32, f32) {
        self.bounds.get().map_or(self.room.get().fallback, |stage| {
            let (w, h) = (f32::from(stage.size.width), f32::from(stage.size.height));
            (w.max(1.0), h.max(1.0))
        })
    }

    pub(super) fn step(&mut self, change: impl FnOnce(&mut ZoomPanState), cx: &mut Context<Self>) {
        self.user_moved = true;
        change(&mut self.viewport);
        let StageRoom {
            content,
            max_height,
            ..
        } = self.room.get();
        let (width, height) = self.size();
        let grown = content.1 * self.viewport.zoom;
        let height = max_height.map_or(height, |max| artifact_stage_height(grown, max));
        self.viewport.clamp_pan(content, (width, height), false);
        self.forget_pointer();
        self.stepped.set(true);
        cx.notify();
    }

    fn hover_at(
        &self,
        hits: &DiagramHitIndex,
        shown_scale: f32,
        pointer: Point<Pixels>,
    ) -> Option<StageHover> {
        let image = self.image_bounds.get()?;
        let at = should_show_hover_callout(shown_scale)
            .then(|| hits.point_under(pointer, image))
            .flatten()?;
        let (index, _) = hits.hit_test(at)?;
        let stage = self.bounds.get().unwrap_or(image);
        let (at, middle) = (pointer - stage.origin, stage.center() - stage.origin);
        Some(StageHover {
            index,
            at: (at.x.into(), at.y.into()),
            quadrant: (at.x > middle.x, at.y > middle.y),
        })
    }

    fn set_hover(&mut self, hover: Option<StageHover>, cx: &mut Context<Self>) {
        let key = |hover: Option<StageHover>| hover.map(|hover| (hover.index, hover.quadrant));
        if key(self.hover) != key(hover) {
            self.hover = hover;
            cx.notify();
        }
    }

    fn drag_to(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let (had_moved, stage) = (self.viewport.has_drag_moved(), self.size());
        let content = self.room.get().content;
        self.viewport.update_drag(pointer, content, stage);
        if self.viewport.has_drag_moved() {
            self.user_moved = true;
            let hovered = self.hover.take().is_some();
            if !self.viewport.fit_mode || !had_moved || hovered {
                cx.notify();
            }
        }
    }

    fn release(
        &mut self,
        event: &MouseUpEvent,
        hits: Option<&DiagramHitIndex>,
        shown_scale: f32,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.viewport.drag.take() else {
            return;
        };
        cx.notify();
        let clicked = !drag.moved && event.click_count == 1;
        if clicked && self.viewport.fit_mode && should_show_hover_callout(shown_scale) {
            let content = self.room.get().content;
            let focus = self.image_bounds.get().zip(hits).and_then(|(image, hits)| {
                hits.focus_point(hits.point_under(event.position, image)?, content)
            });
            if let Some(focus) = focus {
                self.step(|view| view.focus_point_at_100(focus, content), cx);
                self.just_focused = true;
            }
        }
    }
}

pub struct ZoomStageOptions {
    pub id: String,
    pub height: Option<f32>,
    pub max_height: Option<f32>,
    pub base_size: (f32, f32),
    pub default_viewport: (f32, f32),
    pub shown_scale: f32,
    pub hit_index: Option<Arc<DiagramHitIndex>>,
    pub backdrop: Option<AnyElement>,
}

pub fn render_stage_zoom_controls(
    id: &str,
    stage: &Entity<ZoomStageState>,
    shown_scale: f32,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let view = stage.read(cx).viewport;
    let percent = (view.scale(shown_scale) * 100.0).round().clamp(1.0, 400.0);
    let is_natural = !view.fit_mode && percent == 100.0;
    let pill = |name, label: SharedString, active, change: fn(&mut ZoomPanState, f32)| {
        let id = format!("{id}-{name}");
        h_flex()
            .id(SharedString::from(id.clone()))
            .debug_selector(|| id)
            .h(px(22.0))
            .min_w(px(24.0))
            .px(px(6.0))
            .justify_center()
            .rounded(px(5.0))
            .cursor_pointer()
            .text_size(ui_px(11.0))
            .text_color(p.text_secondary)
            .map(|pill| {
                if active {
                    pill.bg(p.row_selected)
                        .text_color(p.text_primary)
                        .font_weight(FontWeight::MEDIUM)
                } else {
                    pill.hover(|pill| pill.bg(p.row_hover))
                }
            })
            .on_click(picks(stage, move |stage, _, cx| {
                stage.step(|view| change(view, shown_scale), cx);
            }))
            .child(label)
    };
    h_flex()
        .debug_selector(|| format!("{id}-zcontrols"))
        .p(px(2.0))
        .gap(px(2.0))
        .rounded(px(7.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(pill("zout", "−".into(), false, |view, scale| {
            view.zoom_to(view.scale(scale) - ZOOM_STEP);
        }))
        .child(pill(
            "zpct",
            format!("{percent}%").into(),
            is_natural,
            |view, _| *view = ZoomPanState::natural_100(),
        ))
        .child(pill("zin", "+".into(), false, |view, scale| {
            view.zoom_to(view.scale(scale) + ZOOM_STEP);
        }))
        .child(pill("zfit", "Fit".into(), view.fit_mode, |view, _| {
            *view = ZoomPanState::default();
        }))
        .into_any_element()
}

pub fn render_zoom_stage(
    opts: ZoomStageOptions,
    stage_state: &Entity<ZoomStageState>,
    content: AnyElement,
    p: SagePalette,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let (id, shown_scale, hits) = (opts.id, opts.shown_scale, opts.hit_index);
    let stage = stage_state.read(cx);
    stage.room.set(StageRoom {
        content: opts.base_size,
        fallback: opts.default_viewport,
        max_height: opts.max_height,
    });
    let view = stage.viewport;
    let hover = (stage.hover).filter(|_| should_show_hover_callout(shown_scale));
    let hovered = hits.as_deref().zip(hover);
    let hovered = hovered.and_then(|(hits, hover)| Some((hits.boxes.get(hover.index)?, hover)));
    let hovered = hovered.filter(|_| view.drag.is_none());
    let callout = hovered
        .map(|(part, hover)| render_hover_callout(part, hover.at, stage.size(), view.fit_mode, p));
    let overlay = hits
        .clone()
        .map(|hits| render_stage_overlay(hits, hover.map(|hover| hover.index), shown_scale, p));
    let group = SharedString::from(format!("{id}-stage-grp"));
    let controls = opts.height.map(|_| {
        div()
            .id(SharedString::from(format!("{id}-zpill-wrap")))
            .absolute()
            .bottom(px(8.0))
            .right(px(8.0))
            .shadow_sm()
            .when(view.fit_mode, |pill| {
                pill.opacity(0.68)
                    .group_hover(group.clone(), |pill| pill.opacity(1.0))
            })
            .on_mouse_move(
                window.listener_for(stage_state, |stage, _: &MouseMoveEvent, _, cx| {
                    cx.stop_propagation();
                    stage.set_hover(None, cx);
                }),
            )
            .child(render_stage_zoom_controls(
                &id,
                stage_state,
                shown_scale,
                p,
                cx,
            ))
    });
    let grabbing = !view.fit_mode && view.has_drag_moved();
    let focusable = view.fit_mode && callout.is_some();
    let stage_id = format!("{id}-stage");
    let hits_on_release = hits.clone();
    div()
        .id(SharedString::from(stage_id.clone()))
        .group(group)
        .debug_selector(|| stage_id)
        .relative()
        .w_full()
        .bg(p.window)
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .map(|stage| match opts.height {
            Some(height) => stage.h(px(height)),
            None => stage.flex_1().h_full().min_h_0(),
        })
        .map(|stage| match (grabbing, focusable, view.fit_mode) {
            (true, ..) => stage.cursor_grabbing(),
            (_, true, _) => stage.cursor_pointer(),
            (_, _, false) => stage.cursor_grab(),
            _ => stage,
        })
        .on_hover(
            window.listener_for(stage_state, |stage, entered: &bool, _, cx| {
                if !entered {
                    stage.set_hover(None, cx);
                }
            }),
        )
        .on_scroll(
            window.listener_for(stage_state, move |stage, event: &ScrollEvent, _, cx| {
                let (room, size) = (stage.room.get(), stage.size());
                let bounds = stage.bounds.get();
                let (content, max_height) = (room.content, room.max_height);
                let view = &mut stage.viewport;
                if view.apply_stage_scroll(event, bounds, content, size, shown_scale, max_height) {
                    stage.user_moved = true;
                    stage.forget_pointer();
                    cx.notify();
                    cx.stop_propagation();
                }
            }),
        )
        .on_mouse_down(
            MouseButton::Left,
            window.listener_for(stage_state, |stage, event: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let just_focused = std::mem::take(&mut stage.just_focused);
                if event.click_count < 2 {
                    stage.viewport.begin_drag(event.position);
                    cx.notify();
                } else if !just_focused && !stage.viewport.fit_mode {
                    stage.step(|view| *view = ZoomPanState::default(), cx);
                }
            }),
        )
        .on_mouse_move(window.listener_for(
            stage_state,
            move |stage, event: &MouseMoveEvent, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    stage.drag_to(event.position, cx);
                } else if let Some(hits) = hits.as_deref()
                    && stage.viewport.drag.is_none()
                {
                    let hover = stage.hover_at(hits, shown_scale, event.position);
                    stage.set_hover(hover, cx);
                }
            },
        ))
        .on_mouse_up(
            MouseButton::Left,
            window.listener_for(stage_state, move |stage, event: &MouseUpEvent, _, cx| {
                stage.release(event, hits_on_release.as_deref(), shown_scale, cx);
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            window.listener_for(stage_state, |stage, _: &MouseUpEvent, _, cx| {
                if stage.viewport.drag.take().is_some() {
                    cx.notify();
                }
            }),
        )
        .children(opts.backdrop)
        .child(bounds_tracker(stage.bounds.clone()))
        .child(
            div()
                .relative()
                .map(|area| {
                    if view.fit_mode {
                        area.size_full()
                            .p(px(STAGE_PAD_PX))
                            .flex()
                            .items_center()
                            .justify_center()
                    } else {
                        area.flex_shrink_0()
                            .left(px(view.pan_x))
                            .top(px(view.pan_y))
                    }
                })
                .child(match overlay {
                    Some(overlay) => div()
                        .relative()
                        .flex_shrink_0()
                        .child(content)
                        .child(bounds_tracker(stage.image_bounds.clone()))
                        .child(overlay)
                        .into_any_element(),
                    None => content,
                }),
        )
        .children(callout)
        .children(controls)
        .into_any_element()
}
