pub fn known_commands() -> &'static sage_acp_core::command_list::placement::KnownCommandTable {
    static TABLE: std::sync::OnceLock<sage_acp_core::command_list::placement::KnownCommandTable> =
        std::sync::OnceLock::new();
    sage_acp_core::command_list::placement::KnownCommandTable::load(
        &TABLE,
        include_bytes!("known_commands.json"),
    )
}

pub const PI_VERSION: &str = "1.5.0";
#[cfg(all(windows, feature = "fixture", debug_assertions))]
pub const PI_SOURCE_COMMIT: &str = "f9a26365568127461c47a07a37dcb42c140a3ac5";

#[derive(Debug, Clone, Copy)]
pub(super) struct LaunchAdmission {
    capabilities: PiBindingCapabilities,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PiBindingCapabilities {
    prompt: bool,
    write_tools: bool,
}

impl LaunchAdmission {
    pub(super) const fn read_only() -> Self {
        Self {
            capabilities: PiBindingCapabilities::read_only_rpc(),
        }
    }

    #[cfg(any(
        test,
        feature = "test-support",
        all(windows, feature = "fixture", debug_assertions)
    ))]
    pub(super) const fn fixture() -> Self {
        Self::read_only()
    }

    pub(super) const fn capabilities(self) -> PiBindingCapabilities {
        self.capabilities
    }
}

impl PiBindingCapabilities {
    const fn read_only_rpc() -> Self {
        Self {
            prompt: true,
            write_tools: false,
        }
    }

    pub(crate) const fn prompt(self) -> bool {
        self.prompt
    }

    pub(crate) const fn write_tools(self) -> bool {
        self.write_tools
    }
}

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
