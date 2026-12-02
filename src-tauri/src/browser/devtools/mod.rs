mod capability;
#[cfg(windows)]
pub(super) mod cdp;
#[cfg(all(test, unix, feature = "cdp-lane"))]
mod cdp_lane;
#[cfg(windows)]
pub(super) mod developer_session;
#[cfg(any(windows, test))]
pub(crate) mod lanes;
#[cfg(all(feature = "cdp-lane", not(unix)))]
compile_error!("the cdp-lane feature runs headless Chromium and is unix-only");
// The command layer links into the app only on Windows; elsewhere it builds for
// its unit tests and the CDP lane.
#[cfg(any(windows, test))]
#[cfg_attr(
    all(test, not(windows)),
    expect(
        dead_code,
        reason = "the command layer links into the app only on Windows"
    )
)]
mod cdp_port;
mod diagnostics;
mod events;
#[cfg(windows)]
pub(super) use events::detach;
#[cfg(windows)]
mod native;
#[cfg(windows)]
pub(crate) use native::NativeDevtools;
#[cfg(windows)]
pub(crate) use native::capture_page_context;
#[cfg(windows)]
pub(crate) use native::capture_user_png;
#[cfg(windows)]
pub(crate) use native::clear_agent_highlight;
#[cfg(windows)]
pub(crate) use native::clear_annotate_outline;
#[cfg(windows)]
pub(crate) use native::pick_element;
#[cfg(windows)]
pub(crate) use native::pick_text_selection;
#[cfg(windows)]
pub(crate) use native::set_annotate;
#[cfg(windows)]
mod oopif_native;
#[cfg(windows)]
mod picks;
#[cfg(windows)]
pub(crate) use picks::{unwatch_picks, watch_picks};
mod screenshot;
mod snapshot;
#[cfg(any(windows, test))]
#[cfg_attr(
    all(test, not(windows)),
    expect(
        dead_code,
        reason = "the command layer links into the app only on Windows"
    )
)]
mod transport;
mod wait;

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

#[cfg(test)]
mod tests;
