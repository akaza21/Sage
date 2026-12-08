//! Keeps the isolated WebView2 browser environment alive after the first
//! browser tab opens so session-only cookies (cookies without `Expires` or
//! `Max-Age`) survive closing every browser tab within a single Sage run, and
//! reopening a tab avoids cold-starting `msedgewebview2.exe`.
//!
//! The anchor hosts `about:blank`, never navigates, is hidden at 1×1, runs at
//! `LOW` memory target (and suspended when supported), and is closed on
//! `browser_clear_data` and app exit.

use std::sync::Mutex;
#[cfg(windows)]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Webview};
#[cfg(windows)]
use tauri::{LogicalPosition, LogicalSize, Manager, WebviewBuilder, WebviewUrl};
#[cfg(windows)]
use url::Url;

#[cfg(windows)]
use super::memory_target;
use super::{BrowserState, lifecycle::close_webview_on_main_thread};

const ANCHOR_IDLE_TEARDOWN: Duration = Duration::from_secs(60);

#[cfg(windows)]
static NEXT_ANCHOR_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct SessionAnchor {
    webview: Mutex<Option<Webview>>,
    idle_since: Mutex<Option<Instant>>,
}

impl SessionAnchor {
    pub(super) fn clear_after_window_destroy(&self) {
        if let Ok(mut slot) = self.webview.lock() {
            *slot = None;
        }
        if let Ok(mut idle) = self.idle_since.lock() {
            *idle = None;
        }
    }

    pub(super) fn has_live(&self) -> bool {
        self.webview.lock().ok().is_some_and(|slot| slot.is_some())
    }
}

/// Lazily creates the parked `about:blank` anchor on Windows once a browser
/// tab opens. Best-effort: failures never block opening a user tab.
#[cfg(windows)]
pub(super) fn ensure_parked(app: &AppHandle, state: &BrowserState) {
    if state.session_anchor.has_live() || state.clearing_data.load(Ordering::Acquire) {
        return;
    }
    let Some(window) = app.get_window("main") else {
        return;
    };
    let Ok(blank) = Url::parse("about:blank") else {
        return;
    };
    let label = format!(
        "browser-session-anchor-{}",
        NEXT_ANCHOR_ID.fetch_add(1, Ordering::Relaxed)
    );
    let builder = WebviewBuilder::new(label, WebviewUrl::External(blank))
        .data_directory(state.profile_dir.clone())
        .on_navigation(|_| false);
    let Ok(webview) = window.add_child(
        builder,
        LogicalPosition::new(0.0, 0.0),
        LogicalSize::new(1.0, 1.0),
    ) else {
        return;
    };
    if webview.hide().is_err() {
        let _ = webview.close();
        return;
    }
    memory_target::keep_less(&webview, true);
    memory_target::try_suspend(&webview);
    if let Ok(mut slot) = state.session_anchor.webview.lock()
        && slot.is_none()
        && !state.clearing_data.load(Ordering::Acquire)
    {
        *slot = Some(webview);
        return;
    }
    let _ = webview.close();
}

#[cfg(not(windows))]
pub(super) fn ensure_parked(_app: &AppHandle, _state: &BrowserState) {}

/// Tears down the parked anchor before clearing browsing data so in-memory
/// session cookies cannot outlive `ClearBrowsingDataAll`.
pub(super) async fn close_if_live(app: &AppHandle, state: &BrowserState) -> Result<(), String> {
    if let Ok(mut idle) = state.session_anchor.idle_since.lock() {
        *idle = None;
    }
    let existing = state
        .session_anchor
        .webview
        .lock()
        .map_err(|error| error.to_string())?
        .take();
    if let Some(webview) = existing {
        close_webview_on_main_thread(app, &state.tabs, webview, false).await?;
    }
    Ok(())
}

pub(super) async fn sweep_idle(
    app: &AppHandle,
    state: &BrowserState,
    has_live_tabs: bool,
    now: Instant,
) {
    if !state.session_anchor.has_live() {
        return;
    }
    let should_close = {
        let Ok(mut idle) = state.session_anchor.idle_since.lock() else {
            return;
        };
        if has_live_tabs {
            *idle = None;
            false
        } else {
            let since = *idle.get_or_insert(now);
            now.saturating_duration_since(since) >= ANCHOR_IDLE_TEARDOWN
        }
    };
    if should_close {
        let _ = close_if_live(app, state).await;
    }
}

pub(super) fn stop_monitor_if_idle(state: &BrowserState) -> bool {
    let active = || {
        state
            .tabs
            .lock()
            .ok()
            .is_some_and(|tabs| !tabs.entries.is_empty())
            || state.session_anchor.has_live()
    };
    if active() {
        return false;
    }
    state
        .residency_monitor
        .store(false, std::sync::atomic::Ordering::Release);
    if active()
        && !state
            .residency_monitor
            .swap(true, std::sync::atomic::Ordering::AcqRel)
    {
        return false;
    }
    true
}
