use sage_core::artifacts::ArtifactKind;
use serde_json::Value;

pub const ARTIFACT_TOOL_NAMES: [&str; 6] = [
    "sage_create_artifact",
    "sage_update_artifact",
    "sage_patch_artifact",
    "sage_publish_file_artifact",
    "sage_read_artifact",
    "sage_list_artifacts",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactToolError {
    InvalidParams(String),
    Capacity(String),
    Unavailable(String),
}

impl std::fmt::Display for ArtifactToolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::InvalidParams(message) | Self::Capacity(message) | Self::Unavailable(message)) =
            self;
        f.write_str(message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsavedArtifact {
    pub tool_call_id: String,
    pub artifact_id: Option<String>,
    pub title: Option<String>,
    pub kind: Option<ArtifactKind>,
    pub language: Option<String>,
    pub content: String,
    pub open: bool,
    pub is_patch: bool,
}

pub trait ArtifactCapability: Send + Sync {
    fn call(&self, tool_name: &str, arguments: Value) -> Result<Value, ArtifactToolError>;

    fn show_unsaved(&self, _artifact: UnsavedArtifact) {}

    fn patched_content(
        &self,
        _artifact_id: &str,
        _edits: &[(&str, &str)],
        _append: Option<&str>,
    ) -> Option<String> {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentsToolError {
    InvalidParams(String),
    Unavailable(String),
    Execution(String),
}

impl AgentsToolError {
    pub fn message(&self) -> &str {
        match self {
            Self::InvalidParams(msg) | Self::Unavailable(msg) | Self::Execution(msg) => msg,
        }
    }
}

pub trait AgentsCapability: Send + Sync {
    fn call(&self, tool_name: &str, arguments: Value) -> Result<Value, AgentsToolError>;
}

pub const AGENTS_MCP_SERVER_NAME: &str = "sage-agents";
pub const ARTIFACTS_MCP_SERVER_NAME: &str = "sage-artifacts";

pub const AGENTS_TOOL_NAMES: &[&str] = &[
    "sage_list_harnesses",
    "sage_spawn_subthread",
    "sage_message_subthread",
    "sage_list_subthreads",
    "sage_read_subthread",
    "sage_wait_subthread",
    "sage_cancel_subthread",
];

pub const HELPER_ARGUMENT: &str = "--sage-browser-mcp-stdio";

pub(crate) fn ends_with_tool(name: &str, tool: &str, separators: &[char]) -> bool {
    name.strip_suffix(tool)
        .is_some_and(|server| server.is_empty() || server.ends_with(separators))
}

pub fn is_agents_tool(name: &str) -> bool {
    AGENTS_TOOL_NAMES
        .iter()
        .any(|tool| ends_with_tool(name, tool, &['_', '/', ':']))
}

#[cfg(test)]
#[test]
fn agents_tool_name_matching_covers_all_harness_prefixes() {
    assert!(is_agents_tool("sage_spawn_subthread"));
    assert!(is_agents_tool("mcp__sage-agents__sage_spawn_subthread"));
    assert!(is_agents_tool("mcp_sage-agents_sage_wait_subthread"));
    assert!(is_agents_tool("sage-agents/sage_list_harnesses"));
    assert!(!is_agents_tool("sage_create_artifact"));
}
