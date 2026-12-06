use serde_json::Value;

use crate::acp::core::artifact_types::ArtifactStreamEventV1;

pub const ARTIFACT_TOOL_NAMES: [&str; 5] = [
    "sage_create_artifact",
    "sage_update_artifact",
    "sage_patch_artifact",
    "sage_read_artifact",
    "sage_list_artifacts",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactToolError {
    InvalidParams(String),
    Capacity(String),
    Unavailable(String),
}

pub trait ArtifactCapability: Send + Sync {
    fn call(&self, tool_name: &str, arguments: Value) -> Result<Value, ArtifactToolError>;

    fn emit_stream(&self, _event: ArtifactStreamEventV1) {}

    fn read_latest_content(&self, _artifact_id: &str) -> Option<String> {
        None
    }
}

pub(crate) const AGENTS_MCP_SERVER_NAME: &str = "sage-agents";

pub(crate) const AGENTS_TOOL_NAMES: &[&str] = &[
    "sage_list_harnesses",
    "sage_spawn_subthread",
    "sage_message_subthread",
    "sage_list_subthreads",
    "sage_read_subthread",
    "sage_wait_subthread",
    "sage_cancel_subthread",
];

pub const HELPER_ARGUMENT: &str = "--sage-browser-mcp-stdio";
