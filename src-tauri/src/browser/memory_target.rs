//! A page out of view asks WebView2 to keep less memory, and asks for the
//! usual amount again when it is shown. Suspended tabs additionally call
//! `ICoreWebView2_3::TrySuspend` / `Resume` to park timers and JS execution
//! while keeping DOM/scroll state intact.

/// Best effort: a WebView2 runtime too old for the setting keeps its memory.
#[cfg(windows)]
pub(super) fn keep_less(webview: &tauri::Webview, hidden: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
        ICoreWebView2_19,
    };
    use windows_core::Interface;

    let level = if hidden {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
    } else {
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
    };
    let _ = webview.with_webview(move |platform| {
        // SAFETY: `with_webview` runs on the WebView2 UI STA thread with a live controller.
        let _ = unsafe {
            platform
                .controller()
                .CoreWebView2()
                .and_then(|core| core.cast::<ICoreWebView2_19>())
                .and_then(|core| core.SetMemoryUsageTargetLevel(level))
        };
    });
}

#[cfg(not(windows))]
pub(super) fn keep_less(_webview: &tauri::Webview, _hidden: bool) {}

/// Best-effort native `TrySuspend` on a hidden WebView2 controller.
#[cfg(windows)]
pub(super) fn try_suspend(webview: &tauri::Webview) {
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::ICoreWebView2_3, TrySuspendCompletedHandler,
    };
    use windows_core::Interface;

    let _ = webview.with_webview(move |platform| {
        // SAFETY: `with_webview` runs on the WebView2 UI STA thread with a live controller; the COM handler is ref-counted by WebView2.
        let _ = unsafe {
            platform
                .controller()
                .CoreWebView2()
                .and_then(|core| core.cast::<ICoreWebView2_3>())
                .and_then(|core| {
                    let handler = TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(())));
                    core.TrySuspend(&handler)
                })
        };
    });
}

#[cfg(not(windows))]
pub(super) fn try_suspend(_webview: &tauri::Webview) {}

/// Resumes a previously suspended WebView2 controller.
#[cfg(windows)]
pub(super) fn resume(webview: &tauri::Webview) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
    use windows_core::Interface;

    let _ = webview.with_webview(move |platform| {
        // SAFETY: `with_webview` runs on the WebView2 UI STA thread with a live controller.
        let _ = unsafe {
            platform
                .controller()
                .CoreWebView2()
                .and_then(|core| core.cast::<ICoreWebView2_3>())
                .and_then(|core| core.Resume())
        };
    });
}

#[cfg(not(windows))]
pub(super) fn resume(_webview: &tauri::Webview) {}
