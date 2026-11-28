pub(crate) fn known_commands() -> &'static crate::acp::command_placement::KnownCommandTable {
    static TABLE: std::sync::OnceLock<crate::acp::command_placement::KnownCommandTable> =
        std::sync::OnceLock::new();
    crate::acp::command_placement::KnownCommandTable::load(
        &TABLE,
        include_bytes!("known_commands.json"),
    )
}

pub const PI_VERSION: &str = "1.5.0";
#[cfg(all(windows, feature = "acp-fixture", debug_assertions))]
pub const PI_SOURCE_COMMIT: &str = "f9a26365568127461c47a07a37dcb42c140a3ac5";
pub const PI_PACKAGE: &str = "@earendil-works/pi-coding-agent";

#[derive(Debug, Clone, Copy)]
pub(super) struct LaunchAdmission {
    capabilities: PiBindingCapabilities,
}

/// What a read-only Pi launch may do: prompt, never write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PiBindingCapabilities {
    prompt: bool,
    write_tools: bool,
}

impl LaunchAdmission {
    pub(super) const fn read_only() -> Self {
        Self {
            capabilities: PiBindingCapabilities::read_only_rpc(),
        }
    }

    #[cfg(any(test, all(windows, feature = "acp-fixture", debug_assertions)))]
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

    pub const fn prompt(self) -> bool {
        self.prompt
    }

    pub const fn write_tools(self) -> bool {
        self.write_tools
    }
}

pub(crate) fn terminal_metadata() -> &'static crate::acp::command_placement::TerminalMetadata {
    static METADATA: std::sync::OnceLock<crate::acp::command_placement::TerminalMetadata> =
        std::sync::OnceLock::new();
    crate::acp::command_placement::TerminalMetadata::load(
        &METADATA,
        include_bytes!("terminal.json"),
        known_commands(),
    )
}
