mod access_modes;
mod auth;
mod capabilities;
mod manifest;
pub(crate) use manifest::known_commands;
mod runtime;
pub(crate) mod sdk;

pub(crate) use crate::acp::bindings::standard_acp::{sanitize, translator, wire};

use crate::acp::bindings::standard_acp::{StandardAcpProfile, profile_for};

pub(crate) const CLAUDE_PROFILE_ID: &str = "claude-code";
/// Historical binding ID recorded by pre-CLN-5 SQLite chats before Claude Code
/// routed solely through `claude-code-sdk`.
pub(crate) const LEGACY_CLAUDE_BINDING_ID: &str = "claude-agent-acp";

pub(crate) fn claude_profile() -> &'static StandardAcpProfile {
    profile_for(CLAUDE_PROFILE_ID).expect("claude profile is a compiled-in row")
}

pub(crate) use access_modes::{
    CLAUDE_SDK_ACCESS_MODES, known_mode, mode_change_admitted, option_admitted, option_target_mode,
    wider_mode,
};
pub(crate) use auth::{is_auth_required_error, is_auth_status_update};
pub(crate) use capabilities::{ClaudeCapabilityOffer, negotiate_capabilities};
pub(crate) use manifest::LAUNCH_ENVIRONMENT_KEYS;
#[cfg(test)]
pub(crate) use runtime::InMemoryClaude;
#[cfg(test)]
pub(crate) use translator::TranslationError;
pub(crate) use translator::{
    AdapterEvent, PromptTerminal, ResourceMapper, StandardAcpTranslator as ClaudeTranslator,
};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod snapshot_mapping_tests;
