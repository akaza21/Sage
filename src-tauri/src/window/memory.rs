use std::{
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use tauri::{AppHandle, Manager, WindowEvent};
use tracing::debug;

use crate::state::AppState;

const HEAP_COMPACT_COOLDOWN: Duration = Duration::from_secs(60);
const PATH_INDEX_IDLE_EVICT: Duration = Duration::from_secs(120);
#[cfg(any(windows, target_os = "linux"))]
const LOW_AVAIL_RAM_BYTES: u64 = 768 * 1024 * 1024;
#[cfg(windows)]
const SMALL_HOST_RAM_BYTES: u64 = 9 * 1024 * 1024 * 1024;

pub(crate) fn is_under_memory_pressure() -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut status = MEMORYSTATUSEX {
            dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: `status` is initialized with `dwLength = size_of::<MEMORYSTATUSEX>()`.
        if unsafe { GlobalMemoryStatusEx(&mut status) } == 0 {
            return false;
        }
        status.ullAvailPhys < LOW_AVAIL_RAM_BYTES
            || status.dwMemoryLoad >= 92
            || (status.ullTotalPhys <= SMALL_HOST_RAM_BYTES && status.dwMemoryLoad >= 88)
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|text| {
                text.lines()
                    .find(|line| line.starts_with("MemAvailable:"))
                    .and_then(|line| line.split_whitespace().nth(1))
                    .and_then(|kb| kb.parse::<u64>().ok())
            })
            .is_some_and(|kb| kb.saturating_mul(1024) < LOW_AVAIL_RAM_BYTES)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

pub(crate) fn reclaim_on_pressure(app: &AppHandle) {
    schedule_idle_memory_reclaim(app, true, false);
}

static LAST_HEAP_COMPACT: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MemoryTarget {
    Low,
    Normal,
}

fn should_compact_heap(idle_rest: bool, now: Instant, last_compact: Option<Instant>) -> bool {
    if !idle_rest {
        return false;
    }
    last_compact
        .map(|last| now.saturating_duration_since(last) >= HEAP_COMPACT_COOLDOWN)
        .unwrap_or(true)
}

#[cfg(any(windows, test))]
fn next_memory_target(minimized: bool, last: Option<MemoryTarget>) -> Option<MemoryTarget> {
    let target = if minimized {
        MemoryTarget::Low
    } else {
        MemoryTarget::Normal
    };
    (last != Some(target)).then_some(target)
}

#[cfg(any(windows, test))]
fn created_webview_target(minimized: bool) -> Option<MemoryTarget> {
    minimized.then_some(MemoryTarget::Low)
}

fn trim_os_allocator(trim_working_set: bool) {
    #[cfg(windows)]
    {
        use windows::Win32::System::Memory::{GetProcessHeap, HEAP_FLAGS, HeapCompact};
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
        // SAFETY: `GetProcessHeap()` returns the calling process's valid default heap handle.
        if let Ok(heap) = unsafe { GetProcessHeap() } {
            // SAFETY: `heap` is the valid default process heap returned by `GetProcessHeap()`.
            let _ = unsafe { HeapCompact(heap, HEAP_FLAGS(0)) };
        }
        if trim_working_set {
            // SAFETY: `GetCurrentProcess()` returns the valid pseudo-handle for this process;
            // passing `usize::MAX` for min/max asks Windows to trim the working set.
            unsafe {
                let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
            }
        }
    }
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let _ = trim_working_set;
        // SAFETY: `malloc_trim(0)` takes no pointers and returns free glibc heap pages to the OS.
        unsafe {
            libc::malloc_trim(0);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = trim_working_set;
        unsafe extern "C" {
            fn malloc_zone_pressure_relief(
                zone: *mut libc::c_void,
                goal: libc::size_t,
            ) -> libc::size_t;
        }
        // SAFETY: Passing NULL for `zone` and `0` for `goal` is documented by Apple libmalloc to
        // relieve pressure across all malloc zones.
        unsafe {
            let _ = malloc_zone_pressure_relief(std::ptr::null_mut(), 0);
        }
    }
    #[cfg(not(any(
        windows,
        all(target_os = "linux", target_env = "gnu"),
        target_os = "macos"
    )))]
    let _ = trim_working_set;
}

fn compact_process_memory_now(app: AppHandle, aggressive: bool) {
    if let Some(state) = app.try_state::<AppState>() {
        state.database.shrink_memory();
        state.settings.shrink_memory();
    }
    if aggressive {
        sage_workspace::path_index::evict_now();
    } else {
        sage_workspace::path_index::evict_if_idle(PATH_INDEX_IDLE_EVICT);
    }
    trim_os_allocator(aggressive);
    debug!(
        aggressive,
        "reclaimed SQLite caches, Quick Open index, and OS allocator memory"
    );
}

fn schedule_idle_memory_reclaim(app: &AppHandle, idle_rest: bool, aggressive: bool) {
    let now = Instant::now();
    let tracker = LAST_HEAP_COMPACT.get_or_init(|| Mutex::new(None));
    let Ok(mut last) = tracker.lock() else {
        return;
    };
    if !aggressive && !should_compact_heap(idle_rest, now, *last) {
        return;
    }
    *last = Some(now);
    drop(last);
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || compact_process_memory_now(app, aggressive));
}

pub(crate) fn handle_window_event(app: &AppHandle, label: &str, event: &WindowEvent) {
    #[cfg(windows)]
    {
        native::handle_window_event(app, label, event);
    }
    #[cfg(not(windows))]
    {
        if matches!(event, WindowEvent::Focused(false)) {
            schedule_idle_memory_reclaim(app, true, false);
        } else if matches!(event, WindowEvent::Resized(_))
            && let Some(window) = app.get_window(label)
        {
            let minimized = window.is_minimized().unwrap_or(false);
            sage_acp_core::visibility::set_window_minimized(minimized);
            if minimized {
                schedule_idle_memory_reclaim(app, true, true);
            }
        }
    }
}

pub(crate) fn init() -> tauri::plugin::TauriPlugin<tauri::Wry> {
    let builder = tauri::plugin::Builder::new("window-memory");
    #[cfg(windows)]
    let builder = builder.on_webview_ready(native::handle_webview_ready);
    builder.build()
}

#[cfg(windows)]
mod native {
    use std::{
        cell::{Cell, RefCell},
        collections::BTreeMap,
    };

    use tauri::{AppHandle, Manager, Webview, WindowEvent};
    use tracing::{debug, warn};
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, ICoreWebView2_3, ICoreWebView2_19,
        },
        TrySuspendCompletedHandler,
    };
    use windows_core::Interface;

    use super::{
        MemoryTarget, created_webview_target, next_memory_target, schedule_idle_memory_reclaim,
    };

    thread_local! {
        static LAST_TARGETS: RefCell<BTreeMap<String, MemoryTarget>> = const { RefCell::new(BTreeMap::new()) };
        static MAIN_HIDDEN_OR_SUSPENDED: Cell<bool> = const { Cell::new(false) };
    }

    pub(super) fn handle_webview_ready(webview: Webview) {
        let window = webview.window();
        let label = window.label();
        let minimized = match window.is_minimized() {
            Ok(minimized) => minimized,
            Err(error) => {
                warn!(window = label, ?error, "window memory state unavailable");
                return;
            }
        };
        if let Some(target) = created_webview_target(minimized)
            && webview.label() == label
        {
            LAST_TARGETS.with_borrow_mut(|targets| targets.insert(label.to_owned(), target));
            let allow_suspend = !window
                .app_handle()
                .try_state::<crate::state::AppState>()
                .is_some_and(|state| state.acp.has_active_lanes());
            apply_memory_target(&webview, label, target, allow_suspend);
            schedule_idle_memory_reclaim(window.app_handle(), true, true);
        }
    }

    pub(super) fn handle_window_event(app: &AppHandle, label: &str, event: &WindowEvent) {
        if matches!(event, WindowEvent::Destroyed) {
            LAST_TARGETS.with_borrow_mut(|targets| targets.remove(label));
            return;
        }
        if matches!(event, WindowEvent::Focused(false)) {
            schedule_idle_memory_reclaim(app, true, false);
            return;
        }
        if !matches!(event, WindowEvent::Resized(_)) {
            return;
        }
        let Some(window) = app.get_window(label) else {
            return;
        };
        let minimized = match window.is_minimized() {
            Ok(minimized) => minimized,
            Err(error) => {
                warn!(window = label, ?error, "window memory state unavailable");
                return;
            }
        };
        let target = LAST_TARGETS.with_borrow_mut(|targets| {
            let target = next_memory_target(minimized, targets.get(label).copied())?;
            targets.insert(label.to_owned(), target);
            Some(target)
        });
        if !minimized
            && target.is_none()
            && MAIN_HIDDEN_OR_SUSPENDED.get()
            && let Some(main_webview) = app.get_webview(label)
        {
            ensure_main_visible_and_resumed(&main_webview);
        }
        if let Some(target) = target {
            let allow_suspend = target == MemoryTarget::Low
                && !app
                    .try_state::<crate::state::AppState>()
                    .is_some_and(|state| state.acp.has_active_lanes());
            let applied_main = if let Some(main_webview) = app.get_webview(label) {
                apply_memory_target(&main_webview, label, target, allow_suspend);
                true
            } else {
                false
            };
            debug!(
                window = label,
                ?target,
                applied_main,
                allow_suspend,
                "window memory target updated"
            );
            sage_acp_core::visibility::set_window_minimized(target == MemoryTarget::Low);
            if target == MemoryTarget::Low {
                schedule_idle_memory_reclaim(app, true, true);
            }
        }
    }

    fn clear_failed_target(label: &str, target: MemoryTarget) {
        LAST_TARGETS.with_borrow_mut(|targets| {
            if targets.get(label) == Some(&target) {
                targets.remove(label);
            }
        });
    }

    fn ensure_main_visible_and_resumed(webview: &Webview) {
        MAIN_HIDDEN_OR_SUSPENDED.set(false);
        let _ = webview.with_webview(|platform| {
            let controller = platform.controller();
            // SAFETY: `with_webview` runs this closure on the GUI STA thread that owns `controller`.
            unsafe {
                let _ = controller.SetIsVisible(true);
                if let Ok(core) = controller.CoreWebView2()
                    && let Ok(core3) = core.cast::<ICoreWebView2_3>()
                {
                    let _ = core3.Resume();
                }
            }
        });
    }

    fn apply_memory_target(
        webview: &Webview,
        window_label: &str,
        target: MemoryTarget,
        allow_suspend: bool,
    ) {
        let label = webview.label().to_owned();
        let callback_window_label = window_label.to_owned();
        if let Err(error) = webview.with_webview(move |platform| {
            let controller = platform.controller();
            // SAFETY: `with_webview` runs this closure on the GUI thread that owns the controller.
            let core = match unsafe { controller.CoreWebView2() } {
                Ok(core) => core,
                Err(error) => {
                    clear_failed_target(&callback_window_label, target);
                    warn!(
                        webview = label,
                        ?error,
                        "WebView2 memory controller unavailable"
                    );
                    return;
                }
            };
            if target == MemoryTarget::Normal {
                MAIN_HIDDEN_OR_SUSPENDED.set(false);
                // SAFETY: `controller` and `core` are live COM interfaces on the GUI STA thread.
                unsafe {
                    let _ = controller.SetIsVisible(true);
                    if let Ok(core3) = core.cast::<ICoreWebView2_3>() {
                        let _ = core3.Resume();
                    }
                }
            }
            if let Ok(core19) = core.cast::<ICoreWebView2_19>() {
                let level = match target {
                    MemoryTarget::Low => COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
                    MemoryTarget::Normal => COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
                };
                // SAFETY: `core19` is a live CoreWebView2 used on its owning GUI thread.
                if let Err(error) = unsafe { core19.SetMemoryUsageTargetLevel(level) } {
                    clear_failed_target(&callback_window_label, target);
                    warn!(
                        webview = label,
                        ?error,
                        "WebView2 memory target update failed"
                    );
                }
            } else {
                debug!(webview = label, "WebView2 runtime lacks memory targets");
            }
            if target == MemoryTarget::Low {
                MAIN_HIDDEN_OR_SUSPENDED.set(true);
                let suspend_label = label.clone();
                // SAFETY: `controller` and `core` are live COM interfaces on the GUI STA thread;
                // setting invisible stops compositor/timer ticks while minimized, and TrySuspend only
                // runs when no live ACP lane can emit IPC events into the browser queue.
                unsafe {
                    let _ = controller.SetIsVisible(false);
                    if allow_suspend && let Ok(core3) = core.cast::<ICoreWebView2_3>() {
                        let handler =
                            TrySuspendCompletedHandler::create(Box::new(move |hr, ok| {
                                debug!(
                                    webview = suspend_label,
                                    ok,
                                    hr = ?hr,
                                    "WebView2 TrySuspend completed"
                                );
                                Ok(())
                            }));
                        let _ = core3.TrySuspend(&handler);
                    }
                }
            }
        }) {
            clear_failed_target(window_label, target);
            warn!(
                webview = webview.label(),
                ?error,
                "WebView2 memory target dispatch failed"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MemoryTarget, created_webview_target, next_memory_target};

    #[test]
    fn webview_created_after_minimize_gets_low_despite_cached_window_target() {
        let cached_target = next_memory_target(true, None);
        assert_eq!(cached_target, Some(MemoryTarget::Low));
        assert_eq!(next_memory_target(true, cached_target), None);
        assert_eq!(created_webview_target(true), Some(MemoryTarget::Low));
        assert_eq!(created_webview_target(false), None);
        assert_eq!(
            next_memory_target(false, cached_target),
            Some(MemoryTarget::Normal)
        );
    }

    #[test]
    fn minimized_windows_request_low_memory() {
        assert_eq!(next_memory_target(true, None), Some(MemoryTarget::Low));
        assert_eq!(
            next_memory_target(true, Some(MemoryTarget::Normal)),
            Some(MemoryTarget::Low)
        );
    }

    #[test]
    fn visible_windows_request_normal_memory() {
        assert_eq!(next_memory_target(false, None), Some(MemoryTarget::Normal));
        assert_eq!(
            next_memory_target(false, Some(MemoryTarget::Low)),
            Some(MemoryTarget::Normal)
        );
    }

    #[test]
    fn repeated_window_states_do_not_reapply_memory_targets() {
        assert_eq!(next_memory_target(true, Some(MemoryTarget::Low)), None);
        assert_eq!(next_memory_target(false, Some(MemoryTarget::Normal)), None);
    }

    #[test]
    fn heap_compaction_requires_idle_rest_and_respects_cooldown() {
        use std::time::{Duration, Instant};

        use super::{HEAP_COMPACT_COOLDOWN, should_compact_heap};

        let start = Instant::now();
        assert!(!should_compact_heap(false, start, None));
        assert!(should_compact_heap(true, start, None));
        assert!(!should_compact_heap(
            true,
            start + Duration::from_secs(10),
            Some(start)
        ));
        assert!(should_compact_heap(
            true,
            start + HEAP_COMPACT_COOLDOWN,
            Some(start)
        ));
    }
}
