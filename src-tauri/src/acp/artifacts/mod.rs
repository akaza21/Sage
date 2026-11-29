pub(crate) mod mcp_tools;
pub(crate) mod service;
#[cfg(test)]
mod tests;
pub(crate) mod types;

pub(crate) use mcp_tools::{
    ARTIFACT_MCP_FRAME_BYTES, ARTIFACT_TOOL_NAMES, ARTIFACT_UPDATED_EVENT, ArtifactCapability,
    ArtifactToolError, artifact_mcp_tools, is_artifact_tool,
};
pub(crate) use service::SessionArtifactCapability;
pub(crate) use types::{
    ArtifactAnnotationDto, ArtifactRecordDto, ArtifactSummaryDto, ArtifactUpdatedEventV1,
};
