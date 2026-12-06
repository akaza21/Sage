pub mod attached;
pub mod attachment;
mod bounds;
mod contract;
pub mod developer;
pub mod element;
#[cfg(test)]
mod fake;
pub mod mcp;
pub mod pause;
pub mod permission;
mod pinned_error;
mod redact;

pub use bounds::{admit_capture_pixels, admit_screenshot};
pub use contract::*;
#[cfg(test)]
pub(crate) use fake::FakeBrowserCapability;
pub use pinned_error::PinnedAppCallError;
pub use redact::{redact_console, redact_url, safe_page_text};

#[cfg(test)]
mod tests;

pub fn valid_page_context_tab_id(tab_id: &str) -> bool {
    tab_id.len() <= 64
        && tab_id
            .strip_prefix("browser-")
            .and_then(|digits| digits.parse::<u64>().ok())
            .is_some_and(|number| number > 0 && tab_id == format!("browser-{number}"))
}
