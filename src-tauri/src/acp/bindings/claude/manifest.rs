pub(crate) fn known_commands() -> &'static crate::acp::command_placement::KnownCommandTable {
    static TABLE: std::sync::OnceLock<crate::acp::command_placement::KnownCommandTable> =
        std::sync::OnceLock::new();
    crate::acp::command_placement::KnownCommandTable::load(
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

pub(crate) fn terminal_metadata() -> &'static crate::acp::command_placement::TerminalMetadata {
    static METADATA: std::sync::OnceLock<crate::acp::command_placement::TerminalMetadata> =
        std::sync::OnceLock::new();
    crate::acp::command_placement::TerminalMetadata::load(
        &METADATA,
        include_bytes!("terminal.json"),
        known_commands(),
    )
}
