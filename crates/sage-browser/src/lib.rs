#![warn(unreachable_pub)]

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
pub mod error;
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
pub mod test_support;
pub mod visibility;

pub use bounds::{admit_capture_pixels, admit_screenshot};
pub use contract::*;
pub use error::*;
pub use pinned_error::PinnedAppCallError;
pub use redact::{redact_console, redact_url, safe_page_text};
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
