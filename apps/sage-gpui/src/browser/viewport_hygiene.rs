//! Pure viewport sizing, CDP `prefers-color-scheme` emulation, and re-exported URL/sandbox hygiene.

mod artifact_sandbox;
mod url_hygiene;

use serde_json::{Value, json};

pub use artifact_sandbox::{
    ARTIFACT_SANDBOX_GUARD_JS, ArtifactSandboxConfig, BrowserPaneMode, SandboxAnnotationMark,
    is_sandbox_request_allowed, sandbox_fetch_command, sandbox_init_commands,
};
pub(super) use url_hygiene::strip_sensitive_query;
pub use url_hygiene::{sanitize_url_for_persistence, sanitize_url_for_prompt};

const MIN_VIEWPORT_PX: f64 = 240.0;
const MAX_VIEWPORT_PX: f64 = 2560.0;
const MAX_PHYSICAL_PX: f64 = 4096.0;
const RESIZE_SYNC_THRESHOLD_PX: u32 = 4;
pub const HOVER_MOVE_INTERVAL_MS: u128 = 36;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverMoveDecision {
    Ignore,
    SendNow,
    DeferTrailing,
}

pub fn decide_hover_move(
    visible: bool,
    frozen: bool,
    has_worker: bool,
    blocked: bool,
    elapsed_ms: Option<u128>,
) -> HoverMoveDecision {
    match (visible && !frozen && has_worker && !blocked, elapsed_ms) {
        (false, _) => HoverMoveDecision::Ignore,
        (true, Some(ms)) if ms < HOVER_MOVE_INTERVAL_MS => HoverMoveDecision::DeferTrailing,
        (true, _) => HoverMoveDecision::SendNow,
    }
}

/// Physical-pixel-exact CDP viewport metrics (`EE5`).
///
/// Chromium lays out the page in CSS pixels (`css_width × css_height = logical / zoom`),
/// rasterizes at `device_scale = display_scale * zoom`, and captures at exact pane physical
/// pixels (`physical_width × physical_height = logical * display_scale`) so GPUI draws 1:1
/// with zero resampling blur at every DPI and zoom level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhysicalViewport {
    pub css_width: u32,
    pub css_height: u32,
    pub device_scale: f64,
    pub physical_width: u32,
    pub physical_height: u32,
    pub display_scale: f64,
    pub zoom: f64,
}

impl PhysicalViewport {
    /// Derives capped physical frame dimensions from CSS viewport dimensions and device scale.
    /// Single source of truth shared by `compute_physical_browser_viewport`, `Page.captureScreenshot`,
    /// `Page.startScreencast`, and screencast frame validation (`W55-P2-3`).
    pub fn from_css_and_scale(css_width: u32, css_height: u32, device_scale: f64) -> Self {
        let css_w = css_width.max(1);
        let css_h = css_height.max(1);
        let dsf = if device_scale.is_finite() && device_scale > 0.0 {
            device_scale.clamp(0.5, 4.0)
        } else {
            1.0
        };
        let raw_w = f64::from(css_w) * dsf;
        let raw_h = f64::from(css_h) * dsf;
        let cap = (MAX_PHYSICAL_PX / raw_w.max(raw_h)).min(1.0);
        Self {
            css_width: css_w,
            css_height: css_h,
            device_scale: dsf,
            physical_width: (raw_w * cap)
                .round()
                .clamp(MIN_VIEWPORT_PX, MAX_PHYSICAL_PX) as u32,
            physical_height: (raw_h * cap)
                .round()
                .clamp(MIN_VIEWPORT_PX, MAX_PHYSICAL_PX) as u32,
            display_scale: dsf,
            zoom: 1.0,
        }
    }

    /// Returns the `Page.captureScreenshot` `clip.scale` factor honoring the 4096 physical cap.
    pub fn clip_scale(&self) -> f64 {
        let raw_max = (f64::from(self.css_width) * self.device_scale)
            .max(f64::from(self.css_height) * self.device_scale);
        (MAX_PHYSICAL_PX / raw_max.max(1.0)).min(1.0)
    }
}

/// Computes physical-pixel-exact CDP viewport metrics for the live browser preview (`EE5`).
pub fn compute_physical_browser_viewport(
    is_desktop: bool,
    preset_dims: (u32, u32),
    container_px: Option<(f32, f32)>,
    zoom_pct: u32,
    display_scale: f64,
) -> PhysicalViewport {
    let dpr = if display_scale.is_finite() && display_scale > 0.0 {
        display_scale.clamp(1.0, 4.0)
    } else {
        1.0
    };
    let (base_w, base_h) = if is_desktop
        && let Some((cw, ch)) = container_px
        && cw.is_finite()
        && ch.is_finite()
        && cw >= 160.0
        && ch >= 160.0
    {
        (
            f64::from(cw)
                .floor()
                .clamp(MIN_VIEWPORT_PX, MAX_VIEWPORT_PX) as u32,
            f64::from(ch)
                .floor()
                .clamp(MIN_VIEWPORT_PX, MAX_VIEWPORT_PX) as u32,
        )
    } else {
        preset_dims
    };
    let zoom = (f64::from(zoom_pct) / 100.0).clamp(0.5, 2.0);
    let device_scale = (dpr * zoom).clamp(0.5, 4.0);
    let css_width = (f64::from(base_w) / zoom)
        .round()
        .clamp(MIN_VIEWPORT_PX, MAX_PHYSICAL_PX) as u32;
    let css_height = (f64::from(base_h) / zoom)
        .round()
        .clamp(MIN_VIEWPORT_PX, MAX_PHYSICAL_PX) as u32;
    let mut vp = PhysicalViewport::from_css_and_scale(css_width, css_height, device_scale);
    vp.display_scale = dpr;
    vp.zoom = zoom;
    vp
}

/// Returns `true` when the desktop preview viewport changed enough to warrant a CDP resize.
pub fn desktop_viewport_needs_sync(last: Option<(u32, u32)>, next: (u32, u32)) -> bool {
    match last {
        None => true,
        Some((lw, lh)) => {
            lw.abs_diff(next.0) >= RESIZE_SYNC_THRESHOLD_PX
                || lh.abs_diff(next.1) >= RESIZE_SYNC_THRESHOLD_PX
        }
    }
}

/// Returns the CSS `prefers-color-scheme` media feature value matching Sage's active theme.
pub const fn prefers_color_scheme_value(dark: bool) -> &'static str {
    if dark { "dark" } else { "light" }
}

/// Builds the exact CDP `Emulation.setEmulatedMedia` parameter payload for Light/Dark sync.
pub fn emulated_color_scheme_params(dark: bool) -> Value {
    json!({
        "features": [{
            "name": "prefers-color-scheme",
            "value": prefers_color_scheme_value(dark),
        }]
    })
}
