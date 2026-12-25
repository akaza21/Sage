//! Persisted normal/maximized window placement with visible-monitor clamping (`S-69`).
//!
//! Never persists minimized/iconic bounds and never launches minimized.

use std::time::Duration;

use gpui::{
    App, AppContext as _, Bounds, Context, DisplayId, Pixels, Window, WindowBounds, point, px, size,
};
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

fn placement_bounds(placement: &WindowPlacement) -> Bounds<Pixels> {
    Bounds::new(
        point(px(placement.x as f32), px(placement.y as f32)),
        size(px(placement.width as f32), px(placement.height as f32)),
    )
}

/// Resolves a persisted `WindowPlacement` onto the best visible monitor in `displays`,
/// clamping size and origin inside that monitor's bounds so disconnected displays or
/// stale coordinates never open off-screen or minimized.
pub fn resolve_startup_window_placement(
    saved: Option<WindowPlacement>,
    displays: &[Bounds<Pixels>],
) -> Option<(WindowPlacement, usize)> {
    let saved = saved?;
    let wanted = placement_bounds(&saved);
    let shown_area = |screen: &Bounds<Pixels>| {
        let shown = screen.intersect(&wanted).size;
        shown.width.as_f32() * shown.height.as_f32()
    };
    let (index, area) = (displays.iter().map(shown_area).enumerate().rev())
        .max_by(|(_, one), (_, other)| one.total_cmp(other))?;
    let screen = displays[index];
    if screen.size.width < px(STORE_MIN_WIDTH) || screen.size.height < px(STORE_MIN_HEIGHT) {
        return None;
    }
    let smallest = size(px(MIN_RESTORE_WIDTH), px(MIN_RESTORE_HEIGHT)).min(&screen.size);
    let size = (wanted.size.max(&smallest))
        .min(&screen.size)
        .map(|length| length.round());
    let origin = if area > 0.0 {
        let last = point(screen.right() - size.width, screen.bottom() - size.height);
        wanted
            .origin
            .clamp(&screen.origin, &last.max(&screen.origin))
    } else {
        Bounds::centered_at(screen.center(), size).origin
    };
    Some((
        WindowPlacement {
            x: origin.x.as_f32().round() as i32,
            y: origin.y.as_f32().round() as i32,
            width: size.width.as_f32() as u32,
            height: size.height.as_f32() as u32,
            maximized: saved.maximized,
        },
        index,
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
    let (x, y) = (bounds.origin.x.as_f32(), bounds.origin.y.as_f32());
    let (w, h) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
    if !x.is_finite()
        || !y.is_finite()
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
    let screens: Vec<_> = displays.iter().map(|display| display.bounds()).collect();
    if let Some((placement, idx)) = resolve_startup_window_placement(saved, &screens) {
        let bounds = placement_bounds(&placement);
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

/// Persists the window's normal/maximized placement when not minimized.
pub fn persist_window_placement(runtime: &BackendRuntime, window: &Window) {
    if let Some(placement) = capture_window_placement(window) {
        let _ = runtime.settings().set_window_placement(placement);
    }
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
    if view.last_window_placement.replace(placement) == Some(placement) {
        return;
    }
    let runtime = view.state.read(cx).runtime.clone();
    view.window_placement_save_task = Some(cx.background_spawn({
        let timer = cx
            .background_executor()
            .timer(Duration::from_millis(WINDOW_PLACEMENT_DEBOUNCE_MS));
        async move {
            timer.await;
            let _ = runtime.settings().set_window_placement(placement);
        }
    }));
}
