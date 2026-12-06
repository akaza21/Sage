#[cfg(windows)]
pub(super) mod cdp;
#[cfg(all(test, unix, feature = "cdp-lane"))]
mod cdp_lane;
#[cfg(windows)]
pub(super) mod developer_session;
#[cfg(all(feature = "cdp-lane", not(unix)))]
compile_error!("the cdp-lane feature runs headless Chromium and is unix-only");
mod events;
#[cfg(windows)]
pub(super) use events::detach;
pub(crate) use sage_browser::devtools::{
    capability, cdp_port, diagnostics, lanes, snapshot, transport,
};
#[cfg(windows)]
mod native;
#[cfg(windows)]
pub(crate) use native::capture_page_context;
#[cfg(windows)]
pub(crate) use native::capture_user_png;
#[cfg(windows)]
pub(crate) use native::clear_agent_highlight;
#[cfg(windows)]
pub(crate) use native::clear_annotate_outline;
#[cfg(all(windows, feature = "native-lane"))]
pub(crate) use native::for_tab;
#[cfg(windows)]
pub(crate) use native::pick_element;
#[cfg(windows)]
pub(crate) use native::pick_text_selection;
#[cfg(windows)]
pub(crate) use native::set_annotate;
#[cfg(windows)]
pub(crate) use native::{
    NativeDevtools, dispatch, dispatch_developer, for_attachment, wake_diagnostics,
};
#[cfg(windows)]
mod oopif_native;
#[cfg(windows)]
mod picks;
#[cfg(windows)]
pub(crate) use picks::{unwatch_picks, watch_picks};

#[cfg(windows)]
pub(crate) fn device_call(
    webview: &tauri::Webview,
    method: &'static str,
    params: &str,
) -> Result<String, crate::acp::browser::BrowserFailure> {
    debug_assert!(
        method.starts_with("Emulation.")
            || matches!(method, "Browser.getVersion" | "Page.getLayoutMetrics")
    );
    cdp::call(
        webview,
        method,
        params,
        4096,
        std::time::Duration::from_secs(2),
    )
}

#[cfg(all(windows, feature = "native-lane"))]
pub(crate) fn lane_call(
    webview: &tauri::Webview,
    method: &str,
    params: &str,
    timeout: std::time::Duration,
) -> Result<String, crate::acp::browser::BrowserFailure> {
    cdp::call(webview, method, params, 1_048_576, timeout)
}
