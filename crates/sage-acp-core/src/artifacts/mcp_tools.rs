pub use super::schema::artifact_mcp_tools;
use super::types::ArtifactSummaryDto;
pub(crate) use crate::host_tools::{ARTIFACT_TOOL_NAMES, ArtifactCapability};

pub const ARTIFACT_MCP_FRAME_BYTES: usize = 600 * 1024;
pub fn is_artifact_tool(name: &str) -> bool {
    ARTIFACT_TOOL_NAMES.contains(&name)
}

pub struct ArtifactMutationEvent {
    pub summary: ArtifactSummaryDto,
    pub open: bool,
    pub is_new: bool,
    pub active_block_text: Option<String>,
    pub active_section_offset: Option<usize>,
}
