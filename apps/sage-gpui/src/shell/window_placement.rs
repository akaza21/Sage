//! Persisted normal/maximized window placement with visible-monitor clamping (`S-69`).
//!
//! Never persists minimized/iconic bounds and never launches minimized.

use gpui::{App, Bounds, Context, DisplayId, Task, Window, WindowBounds, point, px, size};
use sage_workbench_store::WindowPlacement;

use crate::runtime::BackendRuntime;

use super::tray::{extract_window_hwnd, is_native_window_minimized};

pub const DEFAULT_WINDOW_WIDTH: f32 = 1360.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 860.0;
pub const WINDOW_PLACEMENT_DEBOUNCE_MS: u64 = 500;
const MIN_RESTORE_WIDTH: f32 = 640.0;
const MIN_RESTORE_HEIGHT: f32 = 420.0;
const STORE_MIN_WIDTH: f32 = 320.0;
const STORE_MIN_HEIGHT: f32 = 240.0;
const STORE_MAX_DIM: f32 = 16_384.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl DisplayRect {
    fn overlap_area(self, x: f32, y: f32, w: f32, h: f32) -> f32 {
        let left = self.x.max(x);
        let top = self.y.max(y);
        let right = (self.x + self.width).min(x + w);
        let bottom = (self.y + self.height).min(y + h);
        (right - left).max(0.0) * (bottom - top).max(0.0)
    }
}

/// Resolves a persisted `WindowPlacement` onto the best visible monitor in `displays`,
/// clamping size and origin inside that monitor's bounds so disconnected displays or
/// stale coordinates never open off-screen or minimized.
pub fn resolve_startup_window_placement(
    saved: Option<WindowPlacement>,
    displays: &[DisplayRect],
) -> Option<(WindowPlacement, usize)> {
    let saved = saved?;
    if displays.is_empty() {
        return None;
    }
    let sx = saved.x as f32;
    let sy = saved.y as f32;
    let sw = saved.width as f32;
    let sh = saved.height as f32;

    let mut best_idx = 0usize;
    let mut best_area = 0.0_f32;
    for (idx, disp) in displays.iter().enumerate() {
        let area = disp.overlap_area(sx, sy, sw, sh);
        if area > best_area {
            best_area = area;
            best_idx = idx;
        }
    }

    let target = displays[best_idx];
    if target.width < STORE_MIN_WIDTH || target.height < STORE_MIN_HEIGHT {
        return None;
    }
    let min_w = MIN_RESTORE_WIDTH.min(target.width);
    let min_h = MIN_RESTORE_HEIGHT.min(target.height);
    let width = sw.clamp(min_w, target.width).round();
    let height = sh.clamp(min_h, target.height).round();
    let max_x = (target.x + target.width - width).max(target.x);
    let max_y = (target.y + target.height - height).max(target.y);
    let (x, y) = if best_area > 0.0 {
        (
            sx.clamp(target.x, max_x).round(),
            sy.clamp(target.y, max_y).round(),
        )
    } else {
        (
            (target.x + (target.width - width) * 0.5)
                .clamp(target.x, max_x)
                .round(),
            (target.y + (target.height - height) * 0.5)
                .clamp(target.y, max_y)
                .round(),
        )
    };

    Some((
        WindowPlacement {
            x: x as i32,
            y: y as i32,
            width: width as u32,
            height: height as u32,
            maximized: saved.maximized,
        },
        best_idx,
    ))
}

/// Converts GPUI `WindowBounds` into a persistable `WindowPlacement`, returning `None`
/// whenever the window is minimized (`is_minimized`) or has invalid bounds.
pub fn placement_from_window_bounds(
    wb: WindowBounds,
    is_minimized: bool,
) -> Option<WindowPlacement> {
    if is_minimized {
        return None;
    }
    let (bounds, maximized) = match wb {
        WindowBounds::Windowed(b) => (b, false),
        WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => (b, true),
    };
    let x = f32::from(bounds.origin.x);
    let y = f32::from(bounds.origin.y);
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if !x.is_finite()
        || !y.is_finite()
        || !w.is_finite()
        || !h.is_finite()
        || !(STORE_MIN_WIDTH..=STORE_MAX_DIM).contains(&w)
        || !(STORE_MIN_HEIGHT..=STORE_MAX_DIM).contains(&h)
    {
        return None;
    }
    Some(WindowPlacement {
        x: x.round() as i32,
        y: y.round() as i32,
        width: w.round() as u32,
        height: h.round() as u32,
        maximized,
    })
}

/// Computes initial `WindowBounds`, target `DisplayId`, and `want_maximized` from SQLite settings.
pub fn load_startup_window_options(
    runtime: &BackendRuntime,
    cx: &App,
) -> (WindowBounds, Option<DisplayId>, bool) {
    let saved = runtime.settings().window_placement().ok().flatten();
    let displays = cx.displays();
    let rects: Vec<DisplayRect> = displays
        .iter()
        .map(|d| {
            let b = d.bounds();
            DisplayRect {
                x: f32::from(b.origin.x),
                y: f32::from(b.origin.y),
                width: f32::from(b.size.width),
                height: f32::from(b.size.height),
            }
        })
        .collect();
    if let Some((placement, idx)) = resolve_startup_window_placement(saved, &rects) {
        let bounds = Bounds::new(
            point(px(placement.x as f32), px(placement.y as f32)),
            size(px(placement.width as f32), px(placement.height as f32)),
        );
        let wb = if placement.maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        };
        let display_id = displays.get(idx).map(|d| d.id());
        return (wb, display_id, placement.maximized);
    }
    let bounds = Bounds::centered(
        None,
        size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
        cx,
    );
    (WindowBounds::Windowed(bounds), None, false)
}

/// Captures the window's normal/maximized placement, returning `None` when minimized.
pub fn capture_window_placement(window: &Window) -> Option<WindowPlacement> {
    let minimized = is_native_window_minimized(extract_window_hwnd(window));
    placement_from_window_bounds(window.window_bounds(), minimized)
}

/// Captures and persists the window's normal/maximized placement when not minimized.
pub fn persist_window_placement(
    runtime: &BackendRuntime,
    window: &Window,
    last_saved: Option<&mut Option<WindowPlacement>>,
) {
    let Some(placement) = capture_window_placement(window) else {
        return;
    };
    if let Some(slot) = last_saved {
        if *slot == Some(placement) {
            return;
        }
        *slot = Some(placement);
    }
    let _ = runtime.settings().set_window_placement(placement);
}

/// Schedules a debounced (`WINDOW_PLACEMENT_DEBOUNCE_MS`) off-UI-thread placement write (`S-89`),
/// coalescing rapid window move/resize bursts into a single SQLite write.
pub(super) fn schedule_debounced_window_placement(
    view: &mut super::WorkbenchView,
    window: &Window,
    cx: &mut Context<super::WorkbenchView>,
) {
    let Some(placement) = capture_window_placement(window) else {
        return;
    };
    if view.pending_window_placement == Some(placement)
        || (view.pending_window_placement.is_none()
            && view.last_window_placement == Some(placement))
    {
        return;
    }
    view.pending_window_placement = Some(placement);
    let rt = view.state.read(cx).runtime.clone();
    let task: Task<()> = cx.spawn(async move |weak, cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(
                WINDOW_PLACEMENT_DEBOUNCE_MS,
            ))
            .await;
        let save_rt = rt.clone();
        cx.background_executor()
            .spawn(async move {
                let _ = save_rt.settings().set_window_placement(placement);
            })
            .await;
        let _ = weak.update(cx, |this, _| {
            this.last_window_placement = Some(placement);
            if this.pending_window_placement == Some(placement) {
                this.pending_window_placement = None;
            }
        });
    });
    view.window_placement_save_task = Some(task);
}
