use super::profile::StandardAcpProfile;

pub(crate) const UNKNOWN_UPDATE_REASON: &str = "The harness sent a session update this profile does not describe; \
its raw kind is retained and nothing is inferred from it";

pub(crate) const UNKNOWN_NOTIFICATION_REASON: &str = "The harness sent a notification outside the ACP method set; \
its raw method is retained and nothing is inferred from it";

pub(crate) const HARNESS_RPC_ERROR_CODE: &str = "harness_rpc_error";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnmappedUpdate {
    Absorbed,
    Surfaced(&'static str),
}

pub(crate) fn unmapped_update(profile: &StandardAcpProfile, kind: &str) -> UnmappedUpdate {
    let stated = profile
        .vendor_updates
        .iter()
        .find(|(name, _)| *name == kind);
    match (stated, kind) {
        (Some((_, disposition)), _) => *disposition,
        (
            None,
            "user_message_chunk"
            | "available_commands_update"
            | "session_info_update"
            | "current_mode_update"
            | "config_option_update",
        ) => UnmappedUpdate::Absorbed,
        _ => UnmappedUpdate::Surfaced(UNKNOWN_UPDATE_REASON),
    }
}
