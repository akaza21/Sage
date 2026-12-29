use gpui::{Bounds, Pixels, Point, ScrollDelta, ScrollEvent};

use super::normalize::{
    DIAGRAM_NATURAL_FONT_PX, MAX_ZOOM, MIN_READABLE_FONT_PX, MIN_ZOOM, STAGE_PAD_PX,
    ViewportRasterSpec, at_least_one, fitted_scale, stage_room,
};

pub(super) const ZOOM_STEP: f32 = 0.25;
const DRAG_THRESHOLD_PX: f32 = 4.0;
const WHEEL_LINE_PX: f32 = 48.0;

type Pair = (f32, f32);

const MIN_ARTIFACT_FIT_SCALE: f32 = 0.70;

pub fn compute_lightbox_open_view(w: f32, h: f32, stage_w: f32, stage_h: f32) -> ZoomPanState {
    open_view(
        w,
        h,
        stage_w,
        stage_h,
        MIN_READABLE_FONT_PX / DIAGRAM_NATURAL_FONT_PX,
    )
}

pub(super) fn compute_artifact_open_view(
    w: f32,
    h: f32,
    stage_w: f32,
    stage_h: f32,
) -> ZoomPanState {
    open_view(w, h, stage_w, stage_h, MIN_ARTIFACT_FIT_SCALE)
}

fn open_view(w: f32, h: f32, stage_w: f32, stage_h: f32, min_fit: f32) -> ZoomPanState {
    let (size, room) = (at_least_one(w, h), stage_room(stage_w, stage_h));
    let fit_mode = fitted_scale(size, room) >= min_fit;
    let pan = |s: f32, r: f32| {
        if fit_mode {
            0.0
        } else {
            (s - r).max(0.0) * 0.5
        }
    };
    ZoomPanState {
        fit_mode,
        pan_x: pan(size.0, room.0),
        pan_y: pan(size.1, room.1),
        ..ZoomPanState::natural_100()
    }
}

pub(super) const ARTIFACT_MIN_STAGE_H: f32 = 120.0;
pub(super) const RIGHT_PANE_MIN_STAGE_H: f32 = 180.0;

pub(super) fn stage_height_with_floor(display_h: f32, min_h: f32, max_stage_h: f32) -> f32 {
    let floor = min_h.max(ARTIFACT_MIN_STAGE_H);
    (display_h + STAGE_PAD_PX * 2.0).clamp(floor, max_stage_h.max(floor))
}

pub(super) fn artifact_stage_height(display_h: f32, max_stage_h: f32) -> f32 {
    stage_height_with_floor(display_h, ARTIFACT_MIN_STAGE_H, max_stage_h)
}

pub(super) fn right_pane_stage_height(display_h: f32, max_stage_h: f32) -> f32 {
    stage_height_with_floor(display_h, RIGHT_PANE_MIN_STAGE_H, max_stage_h)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomPanState {
    pub zoom: f32,
    pub fit_mode: bool,
    pub pan_x: f32,
    pub pan_y: f32,
    pub(super) drag: Option<Drag>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Drag {
    at: Pair,
    pub moved: bool,
}

impl Default for ZoomPanState {
    fn default() -> Self {
        Self {
            fit_mode: true,
            ..Self::natural_100()
        }
    }
}

impl ZoomPanState {
    pub(crate) const fn natural_100() -> Self {
        Self {
            zoom: 1.0,
            fit_mode: false,
            pan_x: 0.0,
            pan_y: 0.0,
            drag: None,
        }
    }

    pub(crate) fn raster_spec(
        &self,
        (stage_w, stage_h): Pair,
        scale_factor: f32,
    ) -> ViewportRasterSpec {
        ViewportRasterSpec {
            stage_w,
            stage_h,
            fit_mode: self.fit_mode,
            zoom: self.zoom,
            pan_x: self.pan_x,
            pan_y: self.pan_y,
            scale_factor,
        }
    }

    pub(super) fn scale(&self, fitted_scale: f32) -> f32 {
        if self.fit_mode {
            fitted_scale
        } else {
            self.zoom
        }
    }

    pub(super) fn zoom_to(&mut self, zoom: f32) {
        self.zoom = (zoom.clamp(MIN_ZOOM, MAX_ZOOM) * 100.0).round() / 100.0;
        self.fit_mode = false;
    }

    fn wheel_zoom(&mut self, lines: f32, fitted_scale: f32, (cursor_x, cursor_y): Pair) {
        if lines.abs() < 0.001 {
            return;
        }
        let before = self.scale(fitted_scale).max(0.01);
        self.zoom_to(before * (1.0 + (lines * 0.12).clamp(-0.35, 0.35)));
        let grown = self.zoom / before;
        self.pan_x = cursor_x - (cursor_x - self.pan_x) * grown;
        self.pan_y = cursor_y - (cursor_y - self.pan_y) * grown;
    }

    pub(super) fn focus_point_at_100(&mut self, (x, y): Pair, (w, h): Pair) {
        *self = Self {
            pan_x: w * 0.5 - x,
            pan_y: h * 0.5 - y,
            ..Self::natural_100()
        };
    }

    pub(super) fn begin_drag(&mut self, at: Point<Pixels>) {
        self.drag = Some(Drag {
            at: (at.x.into(), at.y.into()),
            moved: false,
        });
    }

    pub(super) fn has_drag_moved(&self) -> bool {
        self.drag.is_some_and(|drag| drag.moved)
    }

    pub(super) fn update_drag(&mut self, to: Point<Pixels>, content: Pair, stage: Pair) {
        let Some(drag) = &mut self.drag else { return };
        let to = (f32::from(to.x), f32::from(to.y));
        let (dx, dy) = (to.0 - drag.at.0, to.1 - drag.at.1);
        drag.moved |= dx.hypot(dy) > DRAG_THRESHOLD_PX;
        if drag.moved && !self.fit_mode {
            drag.at = to;
            self.pan_by((dx, dy), content, stage);
        }
    }

    fn pan_by(&mut self, (dx, dy): Pair, content: Pair, stage: Pair) -> bool {
        let before = (self.pan_x, self.pan_y);
        let (max_x, max_y) = self.pan_limits(content, stage, false);
        let moved =
            |from: f32, by: f32, max: f32| (from + by).clamp((-max).min(from), max.max(from));
        self.pan_x = moved(before.0, dx, max_x);
        self.pan_y = moved(before.1, dy, max_y);
        (self.pan_x - before.0).abs() > 0.01 || (self.pan_y - before.1).abs() > 0.01
    }

    pub(super) fn clamp_pan(&mut self, content: Pair, stage: Pair, stage_grows: bool) {
        let (max_x, max_y) = self.pan_limits(content, stage, stage_grows);
        self.pan_x = self.pan_x.clamp(-max_x, max_x);
        self.pan_y = self.pan_y.clamp(-max_y, max_y);
    }

    fn pan_limits(&self, (w, h): Pair, (stage_w, stage_h): Pair, stage_grows: bool) -> Pair {
        let limit = |side: f32, stage: f32| {
            let hidden = side - stage;
            if hidden > 0.0 {
                hidden * 0.5 + stage * 0.25
            } else {
                0.0
            }
        };
        let (w, h) = (w.max(1.0) * self.zoom, h.max(1.0) * self.zoom);
        let max_y = if stage_grows {
            (h - stage_h).max(0.0) * 0.5 + h.min(stage_h)
        } else {
            limit(h, stage_h)
        };
        (limit(w, stage_w), max_y)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "stage scroll zoom computes clamp against bounds, content, stage, scale, and height floor"
    )]
    pub(super) fn apply_stage_scroll(
        &mut self,
        event: &ScrollEvent,
        bounds: Option<Bounds<Pixels>>,
        content: Pair,
        mut stage: Pair,
        fitted_scale: f32,
        min_stage_h: f32,
        max_stage_h: Option<f32>,
    ) -> bool {
        let (dx, dy) = match event.delta {
            ScrollDelta::Lines(by) => (by.x * WHEEL_LINE_PX, by.y * WHEEL_LINE_PX),
            ScrollDelta::Pixels(by) => (by.x.into(), by.y.into()),
        };
        if event.modifiers.control || event.modifiers.platform {
            let cursor = bounds.map_or((0.0, 0.0), |stage| {
                let from_center = event.position - stage.center();
                (from_center.x.into(), from_center.y.into())
            });
            let before = (self.fit_mode, self.zoom);
            self.wheel_zoom(dy / WHEEL_LINE_PX, fitted_scale, cursor);
            if let Some(max_stage_h) = max_stage_h.filter(|_| before != (self.fit_mode, self.zoom))
            {
                let next = stage_height_with_floor(content.1 * self.zoom, min_stage_h, max_stage_h);
                self.pan_y -= 0.5 * (next - stage.1);
                stage.1 = next;
            }
            self.clamp_pan(content, stage, max_stage_h.is_some());
            return true;
        }
        let wide = content.0 * self.zoom > stage.0 + 1.0;
        let tall = content.1 * self.zoom > stage.1 + 1.0;
        if self.fit_mode || !(wide || tall) {
            return false;
        }
        let sideways = event.modifiers.shift || (wide && !tall && dx.abs() < 0.5);
        let by = if sideways { (dx + dy, 0.0) } else { (dx, dy) };
        self.pan_by(by, content, stage)
    }
}
