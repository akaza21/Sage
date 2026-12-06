use crate::acp::command_placement::KnownCommandTable;

#[cfg(all(test, unix))]
mod native_claude_tests;
mod updates;

pub(crate) use crate::acp::core::harness_discovery::*;
pub(crate) use updates::{PublishedRelease, published_releases, update_sources};

pub(crate) fn known_commands(id: &str) -> Option<fn() -> &'static KnownCommandTable> {
    match id {
        "codex" => Some(crate::acp::bindings::codex::known_commands),
        "claude-code" => Some(crate::acp::bindings::claude::known_commands),
        "pi" => Some(crate::acp::bindings::pi::known_commands),
        _ => None,
    }
}
