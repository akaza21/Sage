mod access_modes;
mod manifest;
pub(crate) use manifest::known_commands;
pub(crate) mod sdk;

pub(crate) use crate::acp::bindings::standard_acp::wire;

/// Subagents one session follows at once; more show as ordinary tool rows.
pub(crate) const OPEN_CHILDREN: usize = 16;

/// Shown with a Claude Code sign-in refusal.
pub(crate) const SIGN_IN_REMEDIATION: &str = "Retry first: Claude Code reads its sign-in again for each request. If it fails again, run claude auth login.";
/// Historical binding ID recorded by earlier SQLite chats before Claude Code
/// routed solely through `claude-code-sdk`.
pub(crate) const LEGACY_CLAUDE_BINDING_ID: &str = "claude-agent-acp";

pub(crate) use access_modes::{
    CLAUDE_SDK_ACCESS_MODES, known_mode, mode_change_admitted, option_admitted, option_target_mode,
    wider_mode,
};
pub(crate) use manifest::LAUNCH_ENVIRONMENT_KEYS;
