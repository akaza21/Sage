//! Pure zoom and drag-to-pan math shared across `DiagramCanvas`, `Lightbox`, and `MediaViewer`.

use gpui::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement as _,
    Styled as _, prelude::FluentBuilder as _, px,
};
use gpui_component::h_flex;

use crate::theme::SagePalette;

pub const MIN_ZOOM: f32 = 0.25;
pub const MAX_ZOOM: f32 = 4.0;
pub const ZOOM_STEP: f32 = 0.25;
pub const ARTIFACT_STAGE_PAD_PX: f32 = 12.0;

/// Computes the framed Artifact Pane stage height from displayed diagram height and max cap (`N2`).
pub fn artifact_stage_height(display_h: f32, max_stage_h: f32) -> f32 {
    (display_h + ARTIFACT_STAGE_PAD_PX * 2.0).clamp(120.0, max_stage_h.max(120.0))
}

/// Interactive zoom & pan viewport state (`25%`..=`400%`, fit mode, bounded drag-to-pan).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZoomPanState {
    pub zoom: f32,
    pub fit_mode: bool,
    pub pan_x: f32,
    pub pan_y: f32,
    pub dragging: bool,
    pub drag_anchor: Option<(f32, f32)>,
}

impl Default for ZoomPanState {
    fn default() -> Self {
        Self::fit()
    }
}

impl ZoomPanState {
    /// Initial state fitted cleanly to the viewport with zero pan offset.
    pub const fn fit() -> Self {
        Self {
            zoom: 1.0,
            fit_mode: true,
            pan_x: 0.0,
            pan_y: 0.0,
            dragging: false,
            drag_anchor: None,
        }
    }

    /// Natural 100% scale with zero pan offset (used by Artifact diagram preview, `L2`).
    pub const fn natural_100() -> Self {
        Self {
            zoom: 1.0,
            fit_mode: false,
            pan_x: 0.0,
            pan_y: 0.0,
            dragging: false,
            drag_anchor: None,
        }
    }

    /// Returns the explicit zoom percentage (25..=400).
    pub fn zoom_percent(&self) -> u32 {
        (self.zoom * 100.0).round().clamp(25.0, 400.0) as u32
    }

    /// Returns the truthful displayed zoom percentage (`L2`): in Fit mode reflects the actual
    /// fitted scale rather than claiming `"100%"` while shrunk.
    pub fn display_zoom_percent(&self, effective_scale: Option<f32>) -> u32 {
        let scale = if self.fit_mode {
            effective_scale.unwrap_or(self.zoom)
        } else {
            self.zoom
        };
        (scale * 100.0).round().clamp(1.0, 400.0) as u32
    }

    /// Sets zoom clamped to `MIN_ZOOM..=MAX_ZOOM`, exiting fit mode.
    pub fn set_zoom(&mut self, next: f32) {
        if !next.is_finite() {
            return;
        }
        let clamped = next.clamp(MIN_ZOOM, MAX_ZOOM);
        self.zoom = (clamped * 100.0).round() / 100.0;
        self.fit_mode = false;
    }

    /// Increases zoom by `+25%` from `effective_scale` (when in Fit mode) or current zoom, clamped to `400%`.
    pub fn zoom_in_from(&mut self, effective_scale: Option<f32>) {
        let base = if self.fit_mode {
            effective_scale.unwrap_or(1.0)
        } else {
            self.zoom
        };
        self.set_zoom(base + ZOOM_STEP);
    }

    /// Decreases zoom by `-25%` from `effective_scale` (when in Fit mode) or current zoom, clamped to `25%`.
    pub fn zoom_out_from(&mut self, effective_scale: Option<f32>) {
        let base = if self.fit_mode {
            effective_scale.unwrap_or(1.0)
        } else {
            self.zoom
        };
        self.set_zoom(base - ZOOM_STEP);
    }

    /// Smooth cursor-anchored multiplicative zoom for `Ctrl + Scroll Wheel` gestures
    /// (positive = zoom in). Keeps the diagram point under `cursor_offset` (relative to stage
    /// center `(cursor_dx, cursor_dy)`) pinned during zoom.
    pub fn apply_wheel_zoom_from(
        &mut self,
        delta_lines: f32,
        effective_scale: Option<f32>,
        cursor_offset: Option<(f32, f32)>,
    ) {
        if !delta_lines.is_finite() || delta_lines.abs() < 0.001 {
            return;
        }
        let old_scale = if self.fit_mode {
            effective_scale.unwrap_or(1.0)
        } else {
            self.zoom
        }
        .max(0.01);
        let (old_pan_x, old_pan_y) = if self.fit_mode {
            (0.0, 0.0)
        } else {
            (self.pan_x, self.pan_y)
        };
        let factor = 1.0 + (delta_lines * 0.12).clamp(-0.35, 0.35);
        self.set_zoom(old_scale * factor);
        let (cdx, cdy) = cursor_offset
            .filter(|(x, y)| x.is_finite() && y.is_finite())
            .unwrap_or((0.0, 0.0));
        let ratio = self.zoom / old_scale;
        self.pan_x = cdx - (cdx - old_pan_x) * ratio;
        self.pan_y = cdy - (cdy - old_pan_y) * ratio;
    }

    /// Cursor-anchored wheel zoom that also compensates `pan_y` by `-0.5 * (new_h - old_h)`
    /// whenever the stage height changes around the same top edge (`N2`).
    pub fn apply_wheel_zoom_with_stage_height(
        &mut self,
        delta_lines: f32,
        effective_scale: Option<f32>,
        cursor_offset: Option<(f32, f32)>,
        old_stage_h: f32,
        new_stage_h: impl FnOnce(f32) -> f32,
    ) -> f32 {
        let prev = (self.fit_mode, self.zoom);
        self.apply_wheel_zoom_from(delta_lines, effective_scale, cursor_offset);
        if (self.fit_mode, self.zoom) == prev {
            return old_stage_h;
        }
        let next_h = new_stage_h(self.zoom);
        if old_stage_h.is_finite() && next_h.is_finite() {
            self.pan_y -= 0.5 * (next_h - old_stage_h);
        }
        next_h
    }

    /// Resets zoom to 100% actual scale with centered pan.
    pub fn reset_to_100(&mut self) {
        self.zoom = 1.0;
        self.fit_mode = false;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
        self.dragging = false;
        self.drag_anchor = None;
    }

    /// Resets zoom and pan back to Fit mode (also invoked on double-click).
    pub fn reset_fit(&mut self) {
        *self = Self::fit();
    }

    /// Starts a drag-to-pan gesture at window pointer coordinates `(x, y)`.
    pub fn begin_drag(&mut self, x: f32, y: f32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        self.dragging = true;
        self.drag_anchor = Some((x, y));
    }

    /// Applies pointer movement during drag-to-pan and clamps pan offsets sensibly.
    pub fn update_drag(
        &mut self,
        x: f32,
        y: f32,
        content_w: f32,
        content_h: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) {
        if !self.dragging || !x.is_finite() || !y.is_finite() {
            return;
        }
        let Some((ax, ay)) = self.drag_anchor else {
            self.drag_anchor = Some((x, y));
            return;
        };
        let (dx, dy) = (x - ax, y - ay);
        if dx.abs() < 0.01 && dy.abs() < 0.01 {
            return;
        }
        self.drag_anchor = Some((x, y));
        let overflows_fit =
            self.fit_mode && (content_w > viewport_w + 1.0 || content_h > viewport_h + 1.0);
        if !overflows_fit {
            self.fit_mode = false;
        }
        let (prev_x, prev_y) = (self.pan_x, self.pan_y);
        self.pan_x += dx;
        self.pan_y += dy;
        self.clamp_pan_without_jump(prev_x, prev_y, content_w, content_h, viewport_w, viewport_h);
    }

    /// Pans by `(dx, dy)` pixels (used for smooth 2D scroll-wheel / trackpad panning on wide
    /// charts) and returns `true` if pan offset changed.
    pub fn pan_by(
        &mut self,
        dx: f32,
        dy: f32,
        content_w: f32,
        content_h: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) -> bool {
        if !dx.is_finite() || !dy.is_finite() || (dx.abs() < 0.01 && dy.abs() < 0.01) {
            return false;
        }
        let (prev_x, prev_y) = (self.pan_x, self.pan_y);
        self.pan_x += dx;
        self.pan_y += dy;
        self.clamp_pan_without_jump(prev_x, prev_y, content_w, content_h, viewport_w, viewport_h);
        (self.pan_x - prev_x).abs() > 0.01 || (self.pan_y - prev_y).abs() > 0.01
    }

    /// Ends the active drag-to-pan gesture.
    pub fn end_drag(&mut self) {
        self.dragging = false;
        self.drag_anchor = None;
    }

    /// Clamps `pan_x` / `pan_y` so content can reach every edge without ever vanishing off-screen
    /// (exact base bounds for Lightbox, Image viewer, drag, plain-wheel pan, and zoom buttons).
    pub fn clamp_pan(&mut self, content_w: f32, content_h: f32, viewport_w: f32, viewport_h: f32) {
        let (max_x, max_y) = self.pan_limits(content_w, content_h, viewport_w, viewport_h, false);
        self.pan_x = self.pan_x.clamp(-max_x, max_x);
        self.pan_y = self.pan_y.clamp(-max_y, max_y);
    }

    /// Clamps `pan_x` / `pan_y` strictly for `Ctrl+Wheel` zoom on the Artifact Pane's growing
    /// stage (`F3`), allowing full vertical pan over diagram height so lower-quarter anchoring
    /// never drifts while the cursor pins the diagram on stage.
    pub fn clamp_pan_growing_stage(
        &mut self,
        content_w: f32,
        content_h: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) {
        let (max_x, max_y) = self.pan_limits(content_w, content_h, viewport_w, viewport_h, true);
        self.pan_x = self.pan_x.clamp(-max_x, max_x);
        self.pan_y = self.pan_y.clamp(-max_y, max_y);
    }

    fn clamp_pan_without_jump(
        &mut self,
        prev_x: f32,
        prev_y: f32,
        content_w: f32,
        content_h: f32,
        viewport_w: f32,
        viewport_h: f32,
    ) {
        let (max_x, max_y) = self.pan_limits(content_w, content_h, viewport_w, viewport_h, false);
        self.pan_x = clamp_axis_without_jump(prev_x, self.pan_x, max_x);
        self.pan_y = clamp_axis_without_jump(prev_y, self.pan_y, max_y);
    }

    fn pan_limits(
        &self,
        content_w: f32,
        content_h: f32,
        viewport_w: f32,
        viewport_h: f32,
        growing_stage: bool,
    ) -> (f32, f32) {
        if viewport_w <= 0.0 || viewport_h <= 0.0 {
            return (0.0, 0.0);
        }
        let sw = if self.fit_mode {
            content_w.max(1.0)
        } else {
            content_w.max(1.0) * self.zoom
        };
        let sh = if self.fit_mode {
            content_h.max(1.0)
        } else {
            content_h.max(1.0) * self.zoom
        };
        if self.fit_mode && sw <= viewport_w + 1.0 && sh <= viewport_h + 1.0 {
            return (0.0, 0.0);
        }
        let pad_x = if self.fit_mode {
            24.0
        } else {
            viewport_w * 0.25
        };
        let pad_y = if self.fit_mode {
            24.0
        } else {
            viewport_h * 0.25
        };
        let max_x =
            ((sw - viewport_w).max(0.0) * 0.5 + if sw > viewport_w { pad_x } else { 0.0 }).max(0.0);
        let max_y = if !self.fit_mode && growing_stage {
            ((sh - viewport_h).max(0.0) * 0.5 + sh.min(viewport_h)).max(0.0)
        } else {
            ((sh - viewport_h).max(0.0) * 0.5 + if sh > viewport_h { pad_y } else { 0.0 }).max(0.0)
        };
        (max_x, max_y)
    }
}

fn clamp_axis_without_jump(prev: f32, next: f32, limit: f32) -> f32 {
    if prev.abs() <= limit {
        next.clamp(-limit, limit)
    } else if prev < -limit {
        next.clamp(prev, limit)
    } else {
        next.clamp(-limit, prev)
    }
}

/// Extracts normalized vertical wheel lines from a GPUI `ScrollEvent` (positive = zoom in).
pub fn scroll_event_zoom_lines(ev: &ScrollEvent) -> f32 {
    match ev.delta {
        ScrollDelta::Lines(pt) => pt.y,
        ScrollDelta::Pixels(pt) => f32::from(pt.y) / 48.0,
    }
}

/// Styling and viewport configuration for [`render_zoom_controls`] (`P3-11`).
pub struct ZoomControlsSpec<'a> {
    pub id: &'a str,
    pub vp: ZoomPanState,
    pub effective_scale: Option<f32>,
    pub palette: SagePalette,
}

/// Renders a reusable compact zoom toolbar (`-` / `100%` / `+` / `Fit`) shared by
/// `DiagramCanvas`, `Lightbox`, and `ImageViewer`.
pub fn render_zoom_controls(
    spec: ZoomControlsSpec<'_>,
    on_out: impl Fn(&mut App) + 'static,
    on_reset_100: impl Fn(&mut App) + 'static,
    on_in: impl Fn(&mut App) + 'static,
    on_fit: impl Fn(&mut App) + 'static,
) -> AnyElement {
    let (id, vp, p) = (spec.id, spec.vp, spec.palette);
    let pct_label = format!("{}%", vp.display_zoom_percent(spec.effective_scale));
    h_flex()
        .p(px(2.0))
        .gap(px(2.0))
        .items_center()
        .rounded(px(7.0))
        .bg(p.popover)
        .border_1()
        .border_color(p.hairline_strong)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(zoom_pill(format!("{id}-zout"), "−", false, p, on_out))
        .child(zoom_pill(
            format!("{id}-zpct"),
            &pct_label,
            !vp.fit_mode && vp.zoom_percent() == 100,
            p,
            on_reset_100,
        ))
        .child(zoom_pill(format!("{id}-zin"), "+", false, p, on_in))
        .child(zoom_pill(
            format!("{id}-zfit"),
            "Fit",
            vp.fit_mode,
            p,
            on_fit,
        ))
        .into_any_element()
}

fn zoom_pill(
    id: String,
    label: &str,
    active: bool,
    p: SagePalette,
    on_click: impl Fn(&mut App) + 'static,
) -> AnyElement {
    let dbg = id.clone();
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || dbg.clone())
        .h(px(22.0))
        .min_w(px(24.0))
        .px(px(6.0))
        .items_center()
        .justify_center()
        .rounded(px(5.0))
        .cursor_pointer()
        .text_size(px(11.0))
        .text_color(if active {
            p.text_primary
        } else {
            p.text_secondary
        })
        .when(active, |d| {
            d.bg(p.row_selected).font_weight(FontWeight::MEDIUM)
        })
        .when(!active, |d| d.hover(|h| h.bg(p.row_hover)))
        .on_click(move |_, _, cx| on_click(cx))
        .child(label.to_owned())
        .into_any_element()
}
