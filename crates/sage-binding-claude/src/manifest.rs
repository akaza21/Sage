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

sage_acp_core::curated_terminal_metadata!(include_bytes!("terminal.json"));
