mod access_modes;
#[cfg(test)]
mod auth;
#[cfg(test)]
mod capabilities;
mod manifest;
pub(crate) use manifest::known_commands;
#[cfg(test)]
mod runtime;
pub(crate) mod sdk;

pub(crate) use crate::acp::bindings::standard_acp::wire;
#[cfg(test)]
pub(crate) use crate::acp::bindings::standard_acp::{sanitize, translator};

#[cfg(test)]
use crate::acp::bindings::standard_acp::StandardAcpProfile;
pub(crate) use crate::acp::bindings::standard_acp::profile_for;

/// Subagents one session follows at once; more show as ordinary tool rows.
pub(crate) const OPEN_CHILDREN: usize = 16;

pub(crate) const CLAUDE_PROFILE_ID: &str = "claude-code";
/// Historical binding ID recorded by pre-CLN-5 SQLite chats before Claude Code
/// routed solely through `claude-code-sdk`.
pub(crate) const LEGACY_CLAUDE_BINDING_ID: &str = "claude-agent-acp";

#[cfg(test)]
pub(crate) fn claude_profile() -> &'static StandardAcpProfile {
    profile_for(CLAUDE_PROFILE_ID).expect("claude profile is a compiled-in row")
}

pub(crate) use access_modes::{
    CLAUDE_SDK_ACCESS_MODES, known_mode, mode_change_admitted, option_admitted, option_target_mode,
    wider_mode,
};
#[cfg(test)]
pub(crate) use auth::{is_auth_required_error, is_auth_status_update};
#[cfg(test)]
pub(crate) use capabilities::{ClaudeCapabilityOffer, negotiate_capabilities};
pub(crate) use manifest::LAUNCH_ENVIRONMENT_KEYS;
#[cfg(test)]
pub(crate) use runtime::InMemoryClaude;
#[cfg(test)]
pub(crate) use translator::TranslationError;
#[cfg(test)]
pub(crate) use translator::{
    AdapterEvent, PromptTerminal, ResourceMapper, StandardAcpTranslator as ClaudeTranslator,
};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod snapshot_mapping_tests;
