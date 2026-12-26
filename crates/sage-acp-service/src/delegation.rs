use sage_acp_protocol::access_mode::SessionAccessMode;

pub(crate) mod mcp;
pub(crate) mod mcp_transport;
pub(crate) mod observer;
pub(crate) mod port;
pub(crate) mod port_ops;
pub(crate) mod runner;
pub(crate) mod schema;
pub(crate) mod spawn_approval;
pub(crate) mod supervisor;
pub(crate) mod supervisor_handle;
pub(crate) mod supervisor_ops;
pub(crate) mod supervisor_queue;
pub(crate) mod supervisor_turn;
pub(crate) mod supervisor_wait;
pub(crate) mod wake;
pub(crate) mod watchdog;
pub(crate) mod wire;

pub fn access_rank(mode: SessionAccessMode) -> u8 {
    match mode {
        SessionAccessMode::ReadOnly => 0,
        SessionAccessMode::Plan => 1,
        SessionAccessMode::Ask => 2,
        SessionAccessMode::AcceptEdits => 3,
        SessionAccessMode::WorkspaceWrite => 4,
        SessionAccessMode::Auto => 5,
        SessionAccessMode::FullAccess => 6,
    }
}

/// Hardening H5: children NEVER inherit `FullAccess`; the ceiling is `Auto`.
pub(crate) fn clamp_access_mode(
    parent: SessionAccessMode,
    requested: SessionAccessMode,
) -> SessionAccessMode {
    [requested, parent, SessionAccessMode::Auto]
        .into_iter()
        .min_by_key(|mode| access_rank(*mode))
        .unwrap_or(SessionAccessMode::ReadOnly)
}
