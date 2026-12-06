pub fn known_commands() -> &'static sage_acp_core::command_list::placement::KnownCommandTable {
    static TABLE: std::sync::OnceLock<sage_acp_core::command_list::placement::KnownCommandTable> =
        std::sync::OnceLock::new();
    sage_acp_core::command_list::placement::KnownCommandTable::load(
        &TABLE,
        include_bytes!("known_commands.json"),
    )
}

use sage_acp_protocol::codex_protocol::PINNED_PROTOCOL_IDENTITY;
use sage_acp_protocol::pinned_schema_sha256;
use serde::Deserialize;

pub const PINNED_SCHEMA_SHA256: &str = pinned_schema_sha256!();

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Platform {
    WindowsX86_64,
    LinuxX86_64,
    MacosAarch64,
    MacosX86_64,
}

#[cfg(any(test, feature = "test-support"))]
impl Platform {
    pub const fn current() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self::WindowsX86_64
        }
        #[cfg(target_os = "linux")]
        {
            Self::LinuxX86_64
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            Self::MacosAarch64
        }
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        {
            Self::MacosX86_64
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct CuratedCapabilityCeiling {
    pub protocol_identity: String,
    pub new_session: bool,
    pub resume_session: bool,
    pub load_session: bool,
    pub close_session: bool,
    pub prompt: bool,
    pub cancel: bool,
    pub model_list: bool,
    pub child_conversation_projection: bool,
    pub collaboration_event_projection: bool,
}

pub(super) fn pinned_capability_ceiling() -> CuratedCapabilityCeiling {
    CuratedCapabilityCeiling {
        protocol_identity: PINNED_PROTOCOL_IDENTITY.into(),
        new_session: true,
        resume_session: true,
        load_session: true,
        close_session: true,
        prompt: true,
        cancel: true,
        model_list: true,
        child_conversation_projection: true,
        collaboration_event_projection: true,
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
