pub use super::schema::artifact_mcp_tools;
pub(crate) use crate::host_tools::{ARTIFACT_TOOL_NAMES, ArtifactCapability};

pub const ARTIFACT_MCP_FRAME_BYTES: usize = 600 * 1024;
pub fn is_artifact_tool(name: &str) -> bool {
    ARTIFACT_TOOL_NAMES.contains(&name)
}
