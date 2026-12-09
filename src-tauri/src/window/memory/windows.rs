use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
};

use tauri::{AppHandle, Manager, Webview, WindowEvent};
use tracing::{debug, warn};
use webview2_com::{
    Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        ICoreWebView2, ICoreWebView2_3, ICoreWebView2_19,
    },
    TrySuspendCompletedHandler,
};
use windows_core::Interface;

use super::{
    MemoryTarget, created_webview_target, next_memory_target, schedule_idle_memory_reclaim,
    should_retry_minimized_suspend,
};

static MAIN_SUSPEND_PENDING: AtomicBool = AtomicBool::new(false);

thread_local! {
    static LAST_TARGETS: RefCell<BTreeMap<String, MemoryTarget>> = const { RefCell::new(BTreeMap::new()) };
    static MAIN_HIDDEN_OR_SUSPENDED: Cell<bool> = const { Cell::new(false) };
}

fn has_running_turns(app: &AppHandle) -> bool {
    app.try_state::<crate::state::AppState>()
        .is_some_and(|state| state.acp.has_running_turns())
}

/// SAFETY: caller must be on the GUI STA thread that owns `core`.
unsafe fn try_suspend_core(core: &ICoreWebView2, label: String, deferred: bool) {
    if let Ok(core3) = core.cast::<ICoreWebView2_3>() {
        let handler = TrySuspendCompletedHandler::create(Box::new(move |hr, ok| {
            debug!(webview = label, ok, hr = ?hr, deferred, "WebView2 TrySuspend completed");
            Ok(())
        }));
        // SAFETY: caller guarantees this runs on the GUI STA thread owning `core`.
        let _ = unsafe { core3.TrySuspend(&handler) };
    }
}

pub(super) fn try_suspend_if_minimized(app: &AppHandle) {
    let pending = MAIN_SUSPEND_PENDING.load(Ordering::Acquire);
    let minimized = sage_acp_core::visibility::is_window_minimized();
    if !minimized {
        if pending {
            MAIN_SUSPEND_PENDING.store(false, Ordering::Release);
        }
        return;
    }
    if !should_retry_minimized_suspend(pending, minimized, has_running_turns(app)) {
        return;
    }
    let Some(main_webview) = app.get_webview("main") else {
        return;
    };
    let app_for_gui = app.clone();
    let _ = main_webview.with_webview(move |platform| {
        let still_minimized = app_for_gui
            .get_window("main")
            .and_then(|w| w.is_minimized().ok())
            .unwrap_or(false);
        if !still_minimized {
            MAIN_SUSPEND_PENDING.store(false, Ordering::Release);
            return;
        }
        if has_running_turns(&app_for_gui) {
            return;
        }
        MAIN_SUSPEND_PENDING.store(false, Ordering::Release);
        MAIN_HIDDEN_OR_SUSPENDED.set(true);
        let controller = platform.controller();
        // SAFETY: `with_webview` runs on the GUI STA thread that owns `controller`.
        unsafe {
            let _ = controller.SetIsVisible(false);
            if let Ok(core) = controller.CoreWebView2() {
                try_suspend_core(&core, "main".to_owned(), true);
            }
        }
    });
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
        let allow_suspend = !has_running_turns(window.app_handle());
        MAIN_SUSPEND_PENDING.store(!allow_suspend, Ordering::Release);
        apply_memory_target(&webview, label, target, allow_suspend);
        schedule_idle_memory_reclaim(window.app_handle(), true, true);
    }
}

pub(super) fn handle_window_event(app: &AppHandle, label: &str, event: &WindowEvent) {
    if matches!(event, WindowEvent::Destroyed) {
        MAIN_SUSPEND_PENDING.store(false, Ordering::Release);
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
        let allow_suspend = target == MemoryTarget::Low && !has_running_turns(app);
        MAIN_SUSPEND_PENDING.store(
            target == MemoryTarget::Low && !allow_suspend,
            Ordering::Release,
        );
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
    MAIN_SUSPEND_PENDING.store(false, Ordering::Release);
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
            // SAFETY: `controller` and `core` are live COM interfaces on the GUI STA thread;
            // setting invisible stops compositor/timer ticks while minimized, and TrySuspend
            // runs when no turn is actively streaming IPC events into the browser queue.
            unsafe {
                let _ = controller.SetIsVisible(false);
                if allow_suspend {
                    try_suspend_core(&core, label.clone(), false);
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
