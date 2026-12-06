use sage_acp_core::command_list::placement::KnownCommandTable;

#[cfg(all(test, unix))]
mod native_claude_tests;
mod updates;

pub(crate) use updates::{PublishedRelease, published_releases, update_sources};

pub(crate) fn known_commands(id: &str) -> Option<fn() -> &'static KnownCommandTable> {
    match id {
        "codex" => Some(sage_binding_codex::known_commands),
        "claude-code" => Some(sage_binding_claude::known_commands),
        "pi" => Some(sage_binding_pi::known_commands),
        _ => None,
    }
}
