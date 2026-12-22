mod mcp;
mod sanitize;
mod store_port;
mod transport;
mod widget_schema;

use std::sync::Arc;

pub use mcp::{
    ArtifactsMcpPort, ArtifactsMcpServer, ArtifactsPortError, CreateArtifactArgs,
    CreateArtifactResult, PatchArtifactArgs, ReadArtifactArgs, UpdateArtifactArgs,
    UpdateArtifactResult, artifacts_mcp_tools,
};
pub use sanitize::validate_artifact_payload;
pub use store_port::StoreArtifactsPort;
pub use transport::{ArtifactsMcpTcpHost, run_artifacts_mcp_bridge_if_requested};

pub const ARTIFACTS_MCP_SERVER_NAME: &str = sage_acp_core::ARTIFACTS_MCP_SERVER_NAME;
pub const ARTIFACTS_MCP_BRIDGE_ARG: &str = "--artifacts-mcp-bridge";

pub(crate) const ARTIFACTS_MCP_ADDR_ENV: &str = "SAGE_ARTIFACTS_MCP_ADDR";
pub(crate) const ARTIFACTS_MCP_TOKEN_ENV: &str = "SAGE_ARTIFACTS_MCP_TOKEN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactsChangedNotice {
    pub project_id: String,
    pub chat_id: String,
    pub artifact_id: String,
    pub version: i64,
}

pub type ArtifactsNoticeSink = Arc<dyn Fn(ArtifactsChangedNotice) + Send + Sync>;
