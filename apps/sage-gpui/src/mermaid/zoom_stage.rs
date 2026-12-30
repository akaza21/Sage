use std::cell::Cell;

use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, ScrollEvent,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use super::chosen_zoom::{StagePlace, chosen_zoom, keep_zoom};
use super::finished::DiagramId;
use super::hit_index::{DiagramHitIndex, should_show_hover_callout};
pub use super::node_annotations::ZoomStageOptions;
use super::node_annotations::{
    DiagramNodeAnnotate, DiagramNodeHooks, StageHover, StageRoom, dispatch_node_click,
    render_stage_viewport_body,
};
use super::stage_overlay::{build_stage_overlays, wrap_stage_controls};
use super::zoom_controls::render_zoom_controls;
use super::zoom_pan::{ZoomPanState, compute_artifact_open_view, stage_height};
use crate::popover::{BoundsCell, bounds_tracker};
use crate::theme::SagePalette;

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
    place: Option<StagePlace>,
    user_moved: bool,
}

impl ZoomStageState {
    pub(super) fn kept_at(place: StagePlace, cx: &App) -> Self {
        let kept = chosen_zoom(&place, cx);
        Self {
            viewport: kept.unwrap_or(ZoomPanState::natural_100()),
            user_moved: kept.is_some(),
            place: Some(place),
            ..Self::default()
        }
    }

    fn keep_view(&mut self, cx: &mut App) {
        self.user_moved = true;
        if let Some(place) = &self.place {
            keep_zoom(place, self.viewport, cx);
        }
    }

    pub(crate) fn take_step(&self) -> bool {
        self.stepped.take()
    }

    pub(crate) fn open_at(&mut self, viewport: ZoomPanState) {
        self.viewport = viewport;
        self.forget_pointer();
    }

    pub(super) fn show(
        &mut self,
        diagram: DiagramId,
        content: (f32, f32),
        width: f32,
        heights: (f32, f32),
    ) {
        let is_new = self.shown.replace(diagram) != Some(diagram);
        if !self.user_moved {
            let opened = compute_artifact_open_view(content.0, content.1, width, heights.1);
            let drag = self.viewport.drag;
            self.viewport = ZoomPanState { drag, ..opened };
        } else if is_new {
            let height = stage_height(content.1 * self.viewport.zoom, heights);
            self.viewport.clamp_pan(content, (width, height), false);
        }
        if is_new {
            self.forget_pointer();
        }
    }

    fn forget_pointer(&mut self) {
        self.just_focused = false;
        self.hover = None;
    }

    fn size(&self) -> (f32, f32) {
        self.bounds.get().map_or(self.room.get().fallback, |stage| {
            (
                f32::from(stage.size.width).max(1.0),
                f32::from(stage.size.height).max(1.0),
            )
        })
    }

    fn step(&mut self, change: impl FnOnce(&mut ZoomPanState), cx: &mut Context<Self>) {
        change(&mut self.viewport);
        let StageRoom {
            content, heights, ..
        } = self.room.get();
        let (width, height) = self.size();
        let grown = content.1 * self.viewport.zoom;
        let height = heights.map_or(height, |heights| stage_height(grown, heights));
        self.viewport.clamp_pan(content, (width, height), false);
        self.keep_view(cx);
        self.forget_pointer();
        self.stepped.set(true);
        cx.notify();
    }

    fn hover_at(
        &self,
        hits: &DiagramHitIndex,
        shown_scale: f32,
        allow_hover: bool,
        pointer: Point<Pixels>,
    ) -> Option<StageHover> {
        let image = self.image_bounds.get()?;
        let ok = allow_hover || should_show_hover_callout(shown_scale);
        let at = ok.then(|| hits.point_under(pointer, image)).flatten()?;
        let (index, _) = hits.hit_test(at)?;
        let stage = self.bounds.get().unwrap_or(image);
        let (at, mid) = (pointer - stage.origin, stage.center() - stage.origin);
        Some(StageHover {
            index,
            at: (at.x.into(), at.y.into()),
            quadrant: (at.x > mid.x, at.y > mid.y),
        })
    }

    fn set_hover(&mut self, hover: Option<StageHover>, cx: &mut Context<Self>) {
        let key = |h: Option<StageHover>| h.map(|h| (h.index, h.quadrant));
        if key(self.hover) != key(hover) {
            self.hover = hover;
            cx.notify();
        }
    }

    fn drag_to(&mut self, pointer: Point<Pixels>, cx: &mut Context<Self>) {
        let (had_moved, stage) = (self.viewport.has_drag_moved(), self.size());
        self.viewport
            .update_drag(pointer, self.room.get().content, stage);
        if self.viewport.has_drag_moved() {
            self.keep_view(cx);
            let hovered = self.hover.take().is_some();
            if !self.viewport.fit_mode || !had_moved || hovered {
                cx.notify();
            }
        }
    }

    fn hit_node(
        &self,
        pos: Point<Pixels>,
        hits: Option<&DiagramHitIndex>,
    ) -> Option<(String, String)> {
        let (image, hits) = self.image_bounds.get().zip(hits)?;
        let (_, part) = hits.hit_test(hits.point_under(pos, image)?)?;
        Some((part.node_id.clone(), part.title.clone()))
    }

    fn release(
        &mut self,
        event: &MouseUpEvent,
        hits: Option<&DiagramHitIndex>,
        (shown_scale, annotate_mode): (f32, bool),
        node_hooks: Option<&DiagramNodeHooks>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(drag) = self.viewport.drag.take() else {
            return;
        };
        cx.notify();
        if drag.moved || event.click_count != 1 {
            return;
        }
        if let Some(hooks) = node_hooks
            && let Some((id, label)) = self.hit_node(event.position, hits)
            && dispatch_node_click(hooks, id, label, event.position, annotate_mode, window, cx)
        {
            return;
        }
        if self.viewport.fit_mode && should_show_hover_callout(shown_scale) {
            let content = self.room.get().content;
            let focus =
                self.image_bounds.get().zip(hits).and_then(|(img, h)| {
                    h.focus_point(h.point_under(event.position, img)?, content)
                });
            if let Some(focus) = focus {
                self.step(|view| view.focus_point_at_100(focus, content), cx);
                self.just_focused = true;
            }
        }
    }

    fn on_scroll_event(&mut self, ev: &ScrollEvent, scale: f32, cx: &mut Context<Self>) {
        let (r, sz, b) = (self.room.get(), self.size(), self.bounds.get());
        if self
            .viewport
            .apply_stage_scroll(ev, b, r.content, sz, scale, r.heights)
        {
            self.keep_view(cx);
            self.forget_pointer();
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn on_left_down(&mut self, ev: &MouseDownEvent, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let just = std::mem::take(&mut self.just_focused);
        if ev.click_count < 2 {
            self.viewport.begin_drag(ev.position);
            cx.notify();
        } else if !just && !self.viewport.fit_mode {
            self.step(|v| *v = ZoomPanState::default(), cx);
        }
    }

    fn on_pointer_move(
        &mut self,
        ev: &MouseMoveEvent,
        hits: Option<&DiagramHitIndex>,
        scale: f32,
        annotate: bool,
        cx: &mut Context<Self>,
    ) {
        if ev.pressed_button == Some(MouseButton::Left) {
            self.drag_to(ev.position, cx);
        } else if let Some(h) = hits
            && self.viewport.drag.is_none()
        {
            let hv = self.hover_at(h, scale, annotate, ev.position);
            self.set_hover(hv, cx);
        }
    }

    fn on_right_down(
        &mut self,
        ev: &MouseDownEvent,
        hits: Option<&DiagramHitIndex>,
        hooks: Option<&DiagramNodeHooks>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(hooks) = hooks
            && let Some((node_id, label)) = self.hit_node(ev.position, hits)
        {
            cx.stop_propagation();
            (hooks.on_annotate)(
                DiagramNodeAnnotate {
                    node_id,
                    label,
                    position: ev.position,
                },
                window,
                cx,
            );
        }
    }
}

pub fn render_stage_zoom_controls(
    id: &str,
    stage: &Entity<ZoomStageState>,
    shown_scale: f32,
    p: SagePalette,
    cx: &App,
) -> AnyElement {
    let (view, stage) = (stage.read(cx).viewport, stage.clone());
    render_zoom_controls(id, view, shown_scale, p, move |change, cx| {
        stage.update(cx, |stage, cx| {
            stage.step(|view| change(view, shown_scale), cx);
        });
    })
}

pub fn render_zoom_stage(
    opts: ZoomStageOptions,
    stage_state: &Entity<ZoomStageState>,
    content: AnyElement,
    p: SagePalette,
    window: &Window,
    cx: &App,
) -> AnyElement {
    render_zoom_stage_full(opts, None, false, stage_state, content, p, window, cx)
}

#[expect(
    clippy::too_many_arguments,
    reason = "zoom stage entry point threads node hooks, annotate flag, stage state, and GPUI context"
)]
pub(super) fn render_zoom_stage_full(
    opts: ZoomStageOptions,
    node_hooks: Option<DiagramNodeHooks>,
    annotate_mode: bool,
    stage_state: &Entity<ZoomStageState>,
    content: AnyElement,
    p: SagePalette,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let (id, scale, hits) = (opts.id, opts.shown_scale, opts.hit_index);
    let stage = stage_state.read(cx);
    stage.room.set(StageRoom {
        content: opts.base_size,
        fallback: opts.default_viewport,
        heights: opts.heights,
    });
    let view = stage.viewport;
    let (callout, overlay) = build_stage_overlays(
        hits.as_ref(),
        stage.hover.map(|h| (h.index, h.at)),
        view.drag.is_some(),
        view.fit_mode,
        annotate_mode,
        node_hooks.as_ref(),
        scale,
        stage.size(),
        p,
    );
    let group = SharedString::from(format!("{id}-stage-grp"));
    let controls = opts.height.map(|_| {
        let pill = render_stage_zoom_controls(&id, stage_state, scale, p, cx);
        let clear = window.listener_for(stage_state, |s, _: &MouseMoveEvent, _, cx| {
            cx.stop_propagation();
            s.set_hover(None, cx);
        });
        wrap_stage_controls(&id, group.clone(), view.fit_mode, pill, clear)
    });
    let (hits_rel, hits_rt, hooks_rel, hooks_rt) =
        (hits.clone(), hits.clone(), node_hooks.clone(), node_hooks);
    let stage_id = format!("{id}-stage");
    let clickable = (annotate_mode && hooks_rel.is_some()) || (view.fit_mode && callout.is_some());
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
        .map(|s| {
            if let Some(h) = opts.height {
                s.h(px(h))
            } else {
                s.flex_1().h_full().min_h_0()
            }
        })
        .map(|s| {
            match (
                !view.fit_mode && view.has_drag_moved(),
                clickable,
                view.fit_mode,
            ) {
                (true, ..) => s.cursor_grabbing(),
                (_, true, _) => s.cursor_pointer(),
                (_, _, false) => s.cursor_grab(),
                _ => s,
            }
        })
        .on_hover(
            window.listener_for(stage_state, |s, entered: &bool, _, cx| {
                if !entered {
                    s.set_hover(None, cx);
                }
            }),
        )
        .on_scroll(window.listener_for(stage_state, move |s, ev, _, cx| {
            s.on_scroll_event(ev, scale, cx);
        }))
        .on_mouse_down(
            MouseButton::Left,
            window.listener_for(stage_state, |s, ev, _, cx| s.on_left_down(ev, cx)),
        )
        .on_mouse_down(
            MouseButton::Right,
            window.listener_for(stage_state, move |s, ev, w, cx| {
                s.on_right_down(ev, hits_rt.as_deref(), hooks_rt.as_ref(), w, cx);
            }),
        )
        .on_mouse_move(window.listener_for(stage_state, move |s, ev, _, cx| {
            s.on_pointer_move(ev, hits.as_deref(), scale, annotate_mode, cx);
        }))
        .on_mouse_up(
            MouseButton::Left,
            window.listener_for(stage_state, move |s, ev, w, cx| {
                s.release(
                    ev,
                    hits_rel.as_deref(),
                    (scale, annotate_mode),
                    hooks_rel.as_ref(),
                    w,
                    cx,
                );
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            window.listener_for(stage_state, |s, _: &MouseUpEvent, _, cx| {
                if s.viewport.drag.take().is_some() {
                    cx.notify();
                }
            }),
        )
        .children(opts.backdrop)
        .child(bounds_tracker(stage.bounds.clone()))
        .child(render_stage_viewport_body(
            view,
            content,
            stage.image_bounds.clone(),
            overlay,
        ))
        .children(callout)
        .children(controls)
        .into_any_element()
}
