pub fn known_commands() -> &'static sage_acp_core::KnownCommandTable {
    static TABLE: std::sync::OnceLock<sage_acp_core::KnownCommandTable> =
        std::sync::OnceLock::new();
    sage_acp_core::KnownCommandTable::load(&TABLE, include_bytes!("known_commands.json"))
}

sage_acp_core::curated_terminal_metadata!(include_bytes!("terminal.json"));
