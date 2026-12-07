pub mod admission;
pub mod annotate;
pub mod attachment;
mod bounds;
pub mod browsing_history;
mod contract;
pub mod developer;
pub mod device;
pub mod devtools;
pub mod downloads;
pub mod element;
mod error;
pub mod favicon;
pub mod history;
pub mod mcp;
pub mod navigation;
pub mod passwords;
pub mod pause;
pub mod permission;
pub mod pinned_apps;
mod pinned_error;
pub mod popup_settle;
mod redact;
pub mod site_permissions;
pub mod teardown;
#[cfg(any(test, feature = "test-support"))]
mod test_support;
pub mod visibility;

pub(crate) use bounds::{admit_capture_pixels, admit_screenshot};
#[cfg(test)]
pub(crate) use contract::dispatch_json;
pub use contract::{
    BrowserAction, BrowserCapability, BrowserCommand, BrowserFailure, BrowserRequest,
    BrowserResponse, BrowserResult, BrowserScope, ConsoleEntry, ElementHandle, FillSecret,
    NetworkEntry, SnapshotNode, ViewportRegion, WaitCondition, dispatch,
};
pub(crate) use contract::{validate_request, validate_result};
pub use error::{
    AttachmentError, BrowsingHistoryError, DeviceAdmitError, DownloadError, ElementError,
    NavigationError, PageCaptureError, PinnedAppError, PopupSettleError, SitePermissionError,
    SitePermissionStoreError, TeardownError,
};
pub use pinned_error::PinnedAppCallError;
pub use redact::redact_console;
pub(crate) use redact::{redact_url, safe_page_text};
#[cfg(any(test, feature = "test-support"))]
pub use test_support::fake::FakeBrowserCapability;

#[cfg(test)]
mod tests;

pub fn valid_page_context_tab_id(tab_id: &str) -> bool {
    tab_id.len() <= 64
        && tab_id
            .strip_prefix("browser-")
            .and_then(|digits| digits.parse::<u64>().ok())
            .is_some_and(|number| number > 0 && tab_id == format!("browser-{number}"))
}
