pub fn known_commands() -> &'static sage_acp_core::KnownCommandTable {
    static TABLE: std::sync::OnceLock<sage_acp_core::KnownCommandTable> =
        std::sync::OnceLock::new();
    sage_acp_core::KnownCommandTable::load(&TABLE, include_bytes!("known_commands.json"))
}

use sage_acp_protocol::pinned_schema_sha256;

pub const PINNED_SCHEMA_SHA256: &str = pinned_schema_sha256!();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    WindowsX86_64,
    LinuxX86_64,
    MacosAarch64,
    MacosX86_64,
}

sage_acp_core::curated_terminal_metadata!(include_bytes!("terminal.json"));
