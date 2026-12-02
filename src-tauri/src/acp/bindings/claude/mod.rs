mod access_modes;
mod manifest;
pub(crate) use manifest::known_commands;
pub(crate) mod sdk;

pub(crate) use crate::acp::bindings::standard_acp::{profile_for, wire};

/// Subagents one session follows at once; more show as ordinary tool rows.
pub(crate) const OPEN_CHILDREN: usize = 16;

pub(crate) const CLAUDE_PROFILE_ID: &str = "claude-code";
/// Historical binding ID recorded by earlier SQLite chats before Claude Code
/// routed solely through `claude-code-sdk`.
pub(crate) const LEGACY_CLAUDE_BINDING_ID: &str = "claude-agent-acp";

pub(crate) use access_modes::{
    CLAUDE_SDK_ACCESS_MODES, known_mode, mode_change_admitted, option_admitted, option_target_mode,
    wider_mode,
};
pub(crate) use manifest::LAUNCH_ENVIRONMENT_KEYS;
