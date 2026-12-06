#![cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "some artifact helpers are used only by the Windows build"
    )
)]

pub(crate) mod mcp_tools;
pub(crate) mod partial_json;
pub(crate) mod schema;
pub(crate) mod service;
pub(crate) mod stream;
#[cfg(test)]
mod tests;
pub(crate) use crate::acp::core::artifact_types as types;

pub(crate) use mcp_tools::{
    ARTIFACT_MCP_FRAME_BYTES, ARTIFACT_STREAM_EVENT, ARTIFACT_UPDATED_EVENT, ArtifactCapability,
    ArtifactToolError, artifact_mcp_tools, is_artifact_tool,
};
#[cfg(windows)]
pub(crate) use service::SessionArtifactCapability;
pub(crate) use stream::{ArtifactStreamTracker, canonical_artifact_tool_name};
pub(crate) use types::{
    ArtifactAnnotationDto, ArtifactRecordDto, ArtifactStreamEventV1, ArtifactSummaryDto,
    ArtifactUpdatedEventV1,
};
