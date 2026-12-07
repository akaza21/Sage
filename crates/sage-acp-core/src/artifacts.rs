pub mod mcp_tools;
pub mod partial_json;
pub mod schema;
pub mod stream;
#[cfg(test)]
mod tests;
pub(crate) use crate::artifact_types as types;

pub use mcp_tools::{
    ARTIFACT_MCP_FRAME_BYTES, ARTIFACT_STREAM_EVENT, ARTIFACT_UPDATED_EVENT, ArtifactCapability,
    ArtifactToolError, artifact_mcp_tools, is_artifact_tool,
};
pub use stream::{ArtifactStreamTracker, canonical_artifact_tool_name};
pub use types::{
    ArtifactAnnotationDto, ArtifactRecordDto, ArtifactStreamEventV1, ArtifactSummaryDto,
    ArtifactUpdatedEventV1,
};
