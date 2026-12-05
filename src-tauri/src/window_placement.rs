use std::{
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow, WindowEvent};
use tracing::warn;

use crate::{
    settings_store::{SettingsStore, WindowPlacement},
    state::AppState,
};

const MIN_CLAMPED_WIDTH: u32 = 640;
const MIN_CLAMPED_HEIGHT: u32 = 420;
const DEBOUNCE_DELAY: Duration = Duration::from_millis(400);
// Windows places minimized windows at (-32000, -32000); ignore sentinel coordinates.
const MINIMIZED_SENTINEL_COORD: i32 = -16_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Default)]
struct PlacementState {
    latest: Option<WindowPlacement>,
    persisted: Option<WindowPlacement>,
}

static STATE: OnceLock<Mutex<PlacementState>> = OnceLock::new();
static FLUSH_GENERATION: AtomicU64 = AtomicU64::new(0);

fn state() -> &'static Mutex<PlacementState> {
    STATE.get_or_init(|| Mutex::new(PlacementState::default()))
}

/// Clamps `saved` onto the currently connected monitor with the largest
/// overlap, falling back to the primary/first monitor if the saved monitor
/// is disconnected so the window never restores off-screen.
pub(crate) fn clamp_placement_to_monitors(
    saved: WindowPlacement,
    monitors: &[MonitorRect],
) -> Option<WindowPlacement> {
    if monitors.is_empty() {
        return None;
    }
    let target = monitors
        .iter()
        .copied()
        .max_by_key(|monitor| intersection_area(saved, *monitor))
        .filter(|monitor| intersection_area(saved, *monitor) > 0)
        .unwrap_or(monitors[0]);

    if target.width == 0 || target.height == 0 {
        return None;
    }
    let min_width = MIN_CLAMPED_WIDTH.min(target.width);
    let min_height = MIN_CLAMPED_HEIGHT.min(target.height);
    let width = saved.width.clamp(min_width, target.width);
    let height = saved.height.clamp(min_height, target.height);
    let max_x = target
        .x
        .saturating_add(i32::try_from(target.width.saturating_sub(width)).unwrap_or(i32::MAX));
    let max_y = target
        .y
        .saturating_add(i32::try_from(target.height.saturating_sub(height)).unwrap_or(i32::MAX));
    let x = saved.x.clamp(target.x, max_x);
    let y = saved.y.clamp(target.y, max_y);
    Some(WindowPlacement {
        x,
        y,
        width,
        height,
        maximized: saved.maximized,
    })
}

fn intersection_area(window: WindowPlacement, monitor: MonitorRect) -> u64 {
    let w_left = i64::from(window.x);
    let w_top = i64::from(window.y);
    let w_right = w_left + i64::from(window.width);
    let w_bottom = w_top + i64::from(window.height);

    let m_left = i64::from(monitor.x);
    let m_top = i64::from(monitor.y);
    let m_right = m_left + i64::from(monitor.width);
    let m_bottom = m_top + i64::from(monitor.height);

    let overlap_w = (w_right.min(m_right) - w_left.max(m_left)).max(0);
    let overlap_h = (w_bottom.min(m_bottom) - w_top.max(m_top)).max(0);
    (overlap_w as u64).saturating_mul(overlap_h as u64)
}

pub(crate) fn configure_main_window(window: &WebviewWindow, app: &AppHandle) {
    let settings = &app.state::<AppState>().settings;
    restore_main_window(window, settings);
    if let Ok(appearance) = settings.ui_appearance() {
        crate::settings_commands::apply_window_theme(&window.as_ref().window(), appearance.theme);
    }
}

pub(crate) fn restore_main_window(window: &WebviewWindow, settings: &SettingsStore) {
    let saved = match settings.window_placement() {
        Ok(Some(placement)) => placement,
        Ok(None) => return,
        Err(error) => {
            warn!(?error, "failed to read saved window placement");
            return;
        }
    };
    let monitors: Vec<MonitorRect> = window
        .available_monitors()
        .unwrap_or_default()
        .into_iter()
        .map(|monitor| {
            let pos = monitor.position();
            let size = monitor.size();
            MonitorRect {
                x: pos.x,
                y: pos.y,
                width: size.width,
                height: size.height,
            }
        })
        .collect();
    let Some(clamped) = clamp_placement_to_monitors(saved, &monitors) else {
        return;
    };
    let _ = window.set_size(PhysicalSize::new(clamped.width, clamped.height));
    let _ = window.set_position(PhysicalPosition::new(clamped.x, clamped.y));
    if clamped.maximized {
        let _ = window.maximize();
    }
    let mut guard = state()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.latest = Some(clamped);
    guard.persisted = Some(clamped);
}

pub(crate) fn handle_window_event(app: &AppHandle, label: &str, event: &WindowEvent) {
    if label != "main" {
        return;
    }
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            if capture_main_window(app) {
                schedule_debounced_flush(app.clone());
            }
        }
        WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed => {
            let _ = capture_main_window(app);
            flush_now(app);
        }
        _ => {}
    }
}

pub(crate) fn flush_on_exit(app: &AppHandle) {
    flush_now(app);
}

fn capture_main_window(app: &AppHandle) -> bool {
    let Some(window) = app.get_webview_window("main") else {
        return false;
    };
    if window.is_minimized().unwrap_or(false) {
        return false;
    }
    let maximized = window.is_maximized().unwrap_or(false);
    let mut guard = state()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let next = if maximized {
        // Preserve the last known non-maximized bounds so un-maximizing or
        // restoring after restart remembers both the monitor and normal size.
        if let Some(mut previous) = guard.latest {
            previous.maximized = true;
            previous
        } else {
            let Ok(pos) = window.outer_position() else {
                return false;
            };
            let Ok(size) = window.inner_size() else {
                return false;
            };
            if pos.x <= MINIMIZED_SENTINEL_COORD
                || pos.y <= MINIMIZED_SENTINEL_COORD
                || size.width < 320
                || size.height < 240
            {
                return false;
            }
            WindowPlacement {
                x: pos.x,
                y: pos.y,
                width: size.width,
                height: size.height,
                maximized: true,
            }
        }
    } else {
        let Ok(pos) = window.outer_position() else {
            return false;
        };
        let Ok(size) = window.inner_size() else {
            return false;
        };
        if pos.x <= MINIMIZED_SENTINEL_COORD
            || pos.y <= MINIMIZED_SENTINEL_COORD
            || size.width < 320
            || size.height < 240
        {
            return false;
        }
        WindowPlacement {
            x: pos.x,
            y: pos.y,
            width: size.width,
            height: size.height,
            maximized: false,
        }
    };
    if guard.latest == Some(next) {
        return false;
    }
    guard.latest = Some(next);
    true
}

fn schedule_debounced_flush(app: AppHandle) {
    let generation = FLUSH_GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(DEBOUNCE_DELAY).await;
        if FLUSH_GENERATION.load(Ordering::Acquire) != generation {
            return;
        }
        let app_for_blocking = app.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || flush_now(&app_for_blocking)).await;
    });
}

fn flush_now(app: &AppHandle) {
    let pending = {
        let guard = state()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match guard.latest {
            Some(latest) if guard.persisted != Some(latest) => latest,
            _ => return,
        }
    };
    if let Some(app_state) = app.try_state::<AppState>() {
        if let Err(error) = app_state.settings.set_window_placement(pending) {
            warn!(?error, "failed to persist window placement");
            return;
        }
        let mut guard = state()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.persisted = Some(pending);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_window_on_secondary_monitor_when_connected() {
        let monitors = [
            MonitorRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
            MonitorRect {
                x: 1920,
                y: 0,
                width: 2560,
                height: 1440,
            },
        ];
        let saved = WindowPlacement {
            x: 2100,
            y: 120,
            width: 1400,
            height: 900,
            maximized: true,
        };
        assert_eq!(clamp_placement_to_monitors(saved, &monitors), Some(saved));
    }

    #[test]
    fn clamps_disconnected_monitor_back_onto_primary_screen() {
        let monitors = [MonitorRect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1080,
        }];
        let saved = WindowPlacement {
            x: 2500,
            y: 120,
            width: 2200,
            height: 1200,
            maximized: false,
        };
        assert_eq!(
            clamp_placement_to_monitors(saved, &monitors),
            Some(WindowPlacement {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
                maximized: false,
            })
        );
    }

    #[test]
    fn settings_store_round_trips_window_placement() {
        let settings = SettingsStore::in_memory().unwrap();
        assert_eq!(settings.window_placement().unwrap(), None);
        let placement = WindowPlacement {
            x: -1200,
            y: 80,
            width: 1280,
            height: 800,
            maximized: true,
        };
        settings.set_window_placement(placement).unwrap();
        assert_eq!(settings.window_placement().unwrap(), Some(placement));
    }
}
