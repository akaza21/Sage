use std::sync::Arc;

use sage_acp_core::{
    ARTIFACT_MCP_FRAME_BYTES, ARTIFACT_SERVER_INSTRUCTIONS, ArtifactToolError, JsonRpcEnvelope,
    canonical_artifact_tool_name,
};
use sage_core::artifacts::{ArtifactKind, ArtifactRecord, ArtifactSummary};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::ARTIFACTS_MCP_SERVER_NAME;
use crate::mcp_rpc::McpServerInfo;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct PatchEdit {
    pub find: String,
    pub replace: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct CreateArtifactArgs {
    #[serde(default, alias = "id", alias = "artifactId")]
    pub artifact_id: Option<String>,
    pub title: String,
    pub kind: String,
    pub content: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub actionable: Option<bool>,
    #[serde(default)]
    pub open: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct UpdateArtifactArgs {
    #[serde(alias = "id", alias = "artifactId")]
    pub artifact_id: String,
    pub content: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default, alias = "resolvedAnnotationIds")]
    pub resolved_annotation_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct PatchArtifactArgs {
    #[serde(alias = "id", alias = "artifactId")]
    pub artifact_id: String,
    #[serde(default)]
    pub edits: Option<Vec<PatchEdit>>,
    #[serde(default)]
    pub find: Option<String>,
    #[serde(default)]
    pub replace: Option<String>,
    #[serde(default)]
    pub append: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default, alias = "resolvedAnnotationIds")]
    pub resolved_annotation_ids: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct PublishFileArtifactArgs {
    #[serde(alias = "id", alias = "artifactId")]
    pub artifact_id: String,
    #[serde(alias = "workspacePath", alias = "path")]
    pub workspace_path: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub open: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct ReadArtifactArgs {
    #[serde(alias = "id", alias = "artifactId")]
    pub artifact_id: String,
    #[serde(default)]
    pub version: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct EmptyArtifactArgs {}

#[derive(Debug, Clone, Serialize)]
pub struct SavedArtifact {
    pub artifact_id: String,
    pub id: String,
    pub version: i64,
    pub title: String,
    pub kind: ArtifactKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    pub unresolved_annotation_count: usize,
    pub updated_at: i64,
}

pub trait ArtifactsMcpPort: Send + Sync + 'static {
    fn create_artifact(&self, args: CreateArtifactArgs)
    -> Result<SavedArtifact, ArtifactToolError>;
    fn update_artifact(&self, args: UpdateArtifactArgs)
    -> Result<SavedArtifact, ArtifactToolError>;
    fn patch_artifact(&self, args: PatchArtifactArgs) -> Result<SavedArtifact, ArtifactToolError>;
    fn publish_file_artifact(
        &self,
        args: PublishFileArtifactArgs,
    ) -> Result<SavedArtifact, ArtifactToolError>;
    fn write_refused(&self) {}
    fn list_artifacts(&self) -> Result<Vec<ArtifactSummary>, ArtifactToolError>;
    fn read_artifact(&self, args: ReadArtifactArgs) -> Result<ArtifactRecord, ArtifactToolError>;
}

pub fn artifacts_mcp_tools() -> Vec<Value> {
    sage_acp_core::artifact_mcp_tools()
}

pub struct ArtifactsMcpServer<P: ArtifactsMcpPort> {
    port: Arc<P>,
}

impl<P: ArtifactsMcpPort> ArtifactsMcpServer<P> {
    pub fn new(port: Arc<P>) -> Self {
        Self { port }
    }

    pub fn handle(&self, frame: &[u8]) -> Option<Vec<u8>> {
        let server = McpServerInfo {
            name: ARTIFACTS_MCP_SERVER_NAME,
            version: env!("CARGO_PKG_VERSION"),
            instructions: ARTIFACT_SERVER_INSTRUCTIONS.to_owned(),
            tools: artifacts_mcp_tools,
        };
        server.answer(frame, ARTIFACT_MCP_FRAME_BYTES, |params| {
            self.handle_tool_call(params)
        })
    }

    fn handle_tool_call(&self, params: Value) -> Value {
        let called = JsonRpcEnvelope::parse_tool_call_params(params)
            .map_err(|error| error.to_string())
            .and_then(|(name, args)| {
                call_artifact_tool(self.port.as_ref(), &name, args)
                    .map_err(|error| error.to_string())
            });
        match called {
            Ok(data) => json!({
                "content": [{"type": "text", "text": serde_json::to_string(&data).unwrap_or_default()}],
                "structuredContent": data,
                "isError": false
            }),
            Err(message) => json!({
                "content": [{"type": "text", "text": message}],
                "isError": true
            }),
        }
    }
}

pub(super) fn call_artifact_tool(
    port: &impl ArtifactsMcpPort,
    name: &str,
    args: Value,
) -> Result<Value, ArtifactToolError> {
    let answer = match name {
        "sage_create_artifact" => decode_tool(args, |a| port.create_artifact(a)),
        "sage_update_artifact" => decode_tool(args, |a| port.update_artifact(a)),
        "sage_patch_artifact" => decode_tool(args, |a| port.patch_artifact(a)),
        "sage_publish_file_artifact" => decode_tool(args, |a| port.publish_file_artifact(a)),
        "sage_list_artifacts" => decode_tool(args, |_: EmptyArtifactArgs| {
            port.list_artifacts()
                .map(|artifacts| json!({ "artifacts": artifacts }))
        }),
        "sage_read_artifact" => decode_tool(args, |a| port.read_artifact(a)),
        _ => Err(ArtifactToolError::InvalidParams(format!(
            "Unknown tool: {name}"
        ))),
    };
    if answer.is_err() && canonical_artifact_tool_name(name).is_some() {
        port.write_refused();
    }
    answer
}

fn decode_tool<A: for<'de> Deserialize<'de>, T: Serialize>(
    args: Value,
    run: impl FnOnce(A) -> Result<T, ArtifactToolError>,
) -> Result<Value, ArtifactToolError> {
    let args = serde_json::from_value::<A>(args)
        .map_err(|e| ArtifactToolError::InvalidParams(format!("Invalid arguments: {e}")))?;
    serde_json::to_value(run(args)?).map_err(|e| ArtifactToolError::Unavailable(e.to_string()))
}
