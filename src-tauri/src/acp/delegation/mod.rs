//! Cross-harness agent delegation (`sage-agents` MCP server + durable
//! `delegated_subthreads` store + orchestration host).

use sage_acp_protocol::access_mode::SessionAccessMode;
use serde::{Deserialize, Serialize};

pub(crate) mod host;
mod host_turns;
pub(crate) mod mcp;
mod mcp_transport;
pub(crate) mod store;
mod store_queries;

pub(crate) const AGENTS_MCP_SERVER_NAME: &str = "sage-agents";
pub(crate) const AGENTS_MCP_BRIDGE_ARG: &str = "--agents-mcp-bridge";
pub(crate) const AGENTS_MCP_ADDR_ENV: &str = "SAGE_AGENTS_MCP_ADDR";
pub(crate) const AGENTS_MCP_TOKEN_ENV: &str = "SAGE_AGENTS_MCP_TOKEN";
pub(crate) const DELEGATED_SUBTHREADS_CHANGED_EVENT: &str = "delegated-subthreads-changed-v1";

pub(crate) const MAX_DELEGATION_DEPTH: i64 = 2;
pub(crate) const MAX_ACTIVE_CHILDREN_PER_PARENT: i64 = 3;
pub(crate) const MAX_ACTIVE_DELEGATED_GLOBAL: i64 = 4;
pub(crate) const MAX_SUBTHREADS_PER_PARENT: i64 = 32;
pub(crate) const MAX_READ_OUTPUT_BYTES: usize = 32_768;

pub(crate) const AGENTS_TOOL_NAMES: &[&str] = &[
    "sage_list_harnesses",
    "sage_spawn_subthread",
    "sage_message_subthread",
    "sage_list_subthreads",
    "sage_read_subthread",
    "sage_wait_subthread",
    "sage_cancel_subthread",
];

pub(crate) fn is_agents_tool(name: &str) -> bool {
    AGENTS_TOOL_NAMES.iter().any(|candidate| {
        name == *candidate
            || name.ends_with(&format!("__{candidate}"))
            || name.ends_with(&format!("_{candidate}"))
            || name.ends_with(&format!("/{candidate}"))
            || name.ends_with(&format!(":{candidate}"))
    })
}

/// Ordered permissiveness rank for the access-mode lattice meet.
/// A delegated child can never escalate above its parent's effective access mode.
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

pub(crate) fn clamp_access_mode(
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

pub(crate) fn parse_access_mode(raw: &str) -> Option<SessionAccessMode> {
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

pub(crate) fn access_mode_wire(mode: SessionAccessMode) -> &'static str {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceMode {
    ReadOnly,
    Shared,
    Worktree,
}

impl WorkspaceMode {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "readOnly" => Some(Self::ReadOnly),
            "shared" => Some(Self::Shared),
            "worktree" => Some(Self::Worktree),
            _ => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "readOnly",
            Self::Shared => "shared",
            Self::Worktree => "worktree",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegatedSubthreadSummary {
    pub child_chat_id: String,
    pub project_id: String,
    pub parent_chat_id: String,
    pub root_chat_id: String,
    pub title: String,
    pub role: String,
    pub depth: i64,
    pub binding_id: Option<String>,
    pub model_id: Option<String>,
    pub access_mode: String,
    pub workspace_mode: String,
    pub status: String,
    pub turn_count: i64,
    pub changed_files_count: i64,
    pub needs_approval: bool,
    pub needs_input: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DelegatedSubthreadRead {
    pub summary: DelegatedSubthreadSummary,
    pub latest_assistant_text: Option<String>,
    pub changed_files: Vec<String>,
    pub artifacts: Vec<String>,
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

    #[test]
    fn agents_tool_name_matching_covers_all_harness_prefixes() {
        assert!(is_agents_tool("sage_spawn_subthread"));
        assert!(is_agents_tool("mcp__sage-agents__sage_spawn_subthread"));
        assert!(is_agents_tool("mcp_sage-agents_sage_wait_subthread"));
        assert!(is_agents_tool("sage-agents/sage_list_harnesses"));
        assert!(!is_agents_tool("sage_create_artifact"));
    }
}
