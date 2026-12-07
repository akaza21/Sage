use sage_acp_protocol::access_mode::SessionAccessMode;
use serde::Serialize;

pub mod mcp;
pub mod mcp_transport;
pub use sage_workbench_store::delegation::{
    DelegatedSubthreadRead, DelegatedSubthreadSummary, MAX_ACTIVE_CHILDREN_PER_PARENT,
    MAX_ACTIVE_DELEGATED_GLOBAL, MAX_DELEGATION_DEPTH, MAX_READ_OUTPUT_BYTES,
    MAX_SUBTHREADS_PER_PARENT, WorkspaceMode, store,
};

pub const AGENTS_MCP_BRIDGE_ARG: &str = "--agents-mcp-bridge";
pub(crate) const AGENTS_MCP_ADDR_ENV: &str = "SAGE_AGENTS_MCP_ADDR";
pub(crate) const AGENTS_MCP_TOKEN_ENV: &str = "SAGE_AGENTS_MCP_TOKEN";
pub const DELEGATED_SUBTHREADS_CHANGED_EVENT: &str = "delegated-subthreads-changed-v1";

fn access_rank(mode: SessionAccessMode) -> u8 {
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

pub fn clamp_access_mode(
    parent: SessionAccessMode,
    requested: Option<SessionAccessMode>,
) -> SessionAccessMode {
    let target = requested.unwrap_or(SessionAccessMode::ReadOnly);
    if access_rank(target) <= access_rank(parent) {
        target
    } else {
        parent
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegatedSubthreadsChangedV1 {
    pub project_id: String,
    pub parent_chat_id: String,
    pub root_chat_id: String,
    pub child_chat_id: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_lattice_meet_never_escalates_child_above_parent() {
        assert_eq!(
            clamp_access_mode(
                SessionAccessMode::ReadOnly,
                Some(SessionAccessMode::FullAccess)
            ),
            SessionAccessMode::ReadOnly
        );
        assert_eq!(
            clamp_access_mode(
                SessionAccessMode::Ask,
                Some(SessionAccessMode::WorkspaceWrite)
            ),
            SessionAccessMode::Ask
        );
        assert_eq!(
            clamp_access_mode(SessionAccessMode::Auto, Some(SessionAccessMode::ReadOnly)),
            SessionAccessMode::ReadOnly
        );
        assert_eq!(
            clamp_access_mode(SessionAccessMode::Auto, None),
            SessionAccessMode::ReadOnly
        );
    }
}
