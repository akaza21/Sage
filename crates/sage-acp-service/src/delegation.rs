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
pub(crate) mod wire_types;

pub const AGENTS_MCP_BRIDGE_ARG: &str = "--agents-mcp-bridge";
pub(crate) const AGENTS_MCP_ADDR_ENV: &str = "SAGE_AGENTS_MCP_ADDR";
pub(crate) const AGENTS_MCP_TOKEN_ENV: &str = "SAGE_AGENTS_MCP_TOKEN";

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
pub fn clamp_access_mode(
    parent: SessionAccessMode,
    requested: Option<SessionAccessMode>,
) -> SessionAccessMode {
    let parent_ceiling = if parent == SessionAccessMode::FullAccess {
        SessionAccessMode::Auto
    } else {
        parent
    };
    let target = requested.unwrap_or(SessionAccessMode::ReadOnly);
    let bounded_target = if target == SessionAccessMode::FullAccess {
        SessionAccessMode::Auto
    } else {
        target
    };
    if access_rank(bounded_target) <= access_rank(parent_ceiling) {
        bounded_target
    } else {
        parent_ceiling
    }
}

pub fn parse_access_mode(raw: &str) -> Option<SessionAccessMode> {
    match raw {
        "readOnly" => Some(SessionAccessMode::ReadOnly),
        "plan" => Some(SessionAccessMode::Plan),
        "ask" => Some(SessionAccessMode::Ask),
        "acceptEdits" => Some(SessionAccessMode::AcceptEdits),
        "workspaceWrite" => Some(SessionAccessMode::WorkspaceWrite),
        "auto" => Some(SessionAccessMode::Auto),
        "fullAccess" => Some(SessionAccessMode::FullAccess),
        _ => None,
    }
}

pub fn access_mode_wire(mode: SessionAccessMode) -> &'static str {
    match mode {
        SessionAccessMode::ReadOnly => "readOnly",
        SessionAccessMode::Plan => "plan",
        SessionAccessMode::Ask => "ask",
        SessionAccessMode::AcceptEdits => "acceptEdits",
        SessionAccessMode::WorkspaceWrite => "workspaceWrite",
        SessionAccessMode::Auto => "auto",
        SessionAccessMode::FullAccess => "fullAccess",
    }
}
