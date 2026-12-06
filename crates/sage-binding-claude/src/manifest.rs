pub fn known_commands() -> &'static sage_acp_core::command_list::placement::KnownCommandTable {
    static TABLE: std::sync::OnceLock<sage_acp_core::command_list::placement::KnownCommandTable> =
        std::sync::OnceLock::new();
    sage_acp_core::command_list::placement::KnownCommandTable::load(
        &TABLE,
        include_bytes!("known_commands.json"),
    )
}

#[cfg(windows)]
pub(crate) const LAUNCH_ENVIRONMENT_KEYS: [&str; 10] = [
    "CLAUDE_CONFIG_DIR",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "PATH",
    "PATHEXT",
    "ComSpec",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
];
#[cfg(not(windows))]
pub(crate) const LAUNCH_ENVIRONMENT_KEYS: [&str; 4] =
    ["CLAUDE_CONFIG_DIR", "HOME", "PATH", "TMPDIR"];

pub(crate) fn terminal_metadata()
-> &'static sage_acp_core::command_list::placement::TerminalMetadata {
    static METADATA: std::sync::OnceLock<sage_acp_core::command_list::placement::TerminalMetadata> =
        std::sync::OnceLock::new();
    sage_acp_core::command_list::placement::TerminalMetadata::load(
        &METADATA,
        include_bytes!("terminal.json"),
        known_commands(),
    )
}
