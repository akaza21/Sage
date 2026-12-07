use sage_acp_core::KnownCommandTable;

#[cfg(all(test, unix))]
mod native_claude_tests;
mod updates;

pub(crate) use updates::{PublishedRelease, published_releases, update_sources};

pub(crate) fn known_commands(id: &str) -> Option<fn() -> &'static KnownCommandTable> {
    sage_acp_service::known_commands(id)
}
