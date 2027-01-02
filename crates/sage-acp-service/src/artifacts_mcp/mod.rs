mod mcp;
mod publish_file;
mod sanitize;
mod store_port;
mod transport;

use std::sync::Arc;

use sage_acp_core::UnsavedArtifact;

pub use mcp::{
    ArtifactsMcpPort, ArtifactsMcpServer, CreateArtifactArgs, PatchArtifactArgs, PatchEdit,
    PublishFileArtifactArgs, ReadArtifactArgs, SavedArtifact, UpdateArtifactArgs,
    artifacts_mcp_tools,
};
pub use sanitize::validate_artifact_payload;
pub use store_port::{ActiveTurnResolver, ProjectRootsResolver, StoreArtifactsPort};
pub use transport::{
    ArtifactsMcpStopHandle, ArtifactsMcpTcpHost, run_artifacts_mcp_bridge_if_requested,
};

pub const ARTIFACTS_MCP_SERVER_NAME: &str = sage_acp_core::ARTIFACTS_MCP_SERVER_NAME;
pub const ARTIFACTS_MCP_BRIDGE_ARG: &str = "--artifacts-mcp-bridge";

pub(crate) const ARTIFACTS_MCP_ADDR_ENV: &str = "SAGE_ARTIFACTS_MCP_ADDR";
pub(crate) const ARTIFACTS_MCP_TOKEN_ENV: &str = "SAGE_ARTIFACTS_MCP_TOKEN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactsNotice {
    pub project_id: String,
    pub chat_id: String,
    pub change: ArtifactChange,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactChange {
    Writing(UnsavedArtifact),
    Saved { artifact_id: String, version: i64 },
    Refused,
}

pub type ArtifactsNoticeSink = Arc<dyn Fn(ArtifactsNotice) + Send + Sync>;
