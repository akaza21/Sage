mod access_modes;
mod manifest;
pub(crate) use manifest::known_commands;
pub(crate) mod sdk;

pub(crate) use sage_acp_core::wire;

pub(crate) const OPEN_CHILDREN: usize = 16;

pub(crate) const SIGN_IN_REMEDIATION: &str = "Retry first: Claude Code reads its sign-in again for each request. If it fails again, run claude auth login.";
pub(crate) const LEGACY_CLAUDE_BINDING_ID: &str = "claude-agent-acp";

pub(crate) use access_modes::{
    known_mode, mode_change_admitted, option_admitted, option_target_mode, wider_mode,
};
pub(crate) use manifest::LAUNCH_ENVIRONMENT_KEYS;
