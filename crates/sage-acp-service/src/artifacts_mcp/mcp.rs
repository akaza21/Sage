use std::sync::Arc;

use sage_acp_core::{
    ARTIFACT_MCP_FRAME_BYTES, ArtifactToolError, JsonRpcEnvelope, canonical_artifact_tool_name,
};
use sage_core::artifacts::{
    ArtifactKind, ArtifactRecord, ArtifactSummary, MAX_CONTENT_BYTES, MAX_SUMMARY_BYTES,
    MAX_TITLE_BYTES,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::ARTIFACTS_MCP_SERVER_NAME;
use crate::mcp_rpc::McpServerInfo;

const SERVER_INSTRUCTIONS: &str = "Sage local Artifact tools. ALWAYS call sage_create_artifact with kind 'mermaid', 'svg', or 'html' for architecture, flow, sequence, ER, state, or UI diagrams instead of ASCII/Unicode text boxes, and use 'markdown', 'csv', 'code', 'image', 'audio', or 'video' for structured deliverables. HTML artifacts run offline with auto-synced Light/Dark CSS tokens (--sage-bg, --sage-surface, --sage-fg, --sage-muted, --sage-border, --sage-accent, --sage-success, --sage-warning, --sage-danger, --sage-chart-1..6, --sage-radius, --sage-font-sans, --sage-font-mono). Use sage_update_artifact or sage_patch_artifact to publish v2..vN revisions, and sage_list_artifacts / sage_read_artifact to inspect artifacts and unresolved user highlight annotations.";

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
    fn write_refused(&self) {}
    fn list_artifacts(&self) -> Result<Vec<ArtifactSummary>, ArtifactToolError>;
    fn read_artifact(&self, args: ReadArtifactArgs) -> Result<ArtifactRecord, ArtifactToolError>;
}

pub fn artifacts_mcp_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "sage_create_artifact",
            "description": "Create a rich local artifact in Sage's Artifact pane. ALWAYS use kind 'mermaid', 'svg', or 'html' for architecture, flow, sequence, ER, state, or UI diagrams instead of ASCII text boxes. Supports markdown, mermaid, svg, html, csv, code, image, audio, and video.",
            "annotations": { "destructiveHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["title", "kind", "content"],
                "additionalProperties": false,
                "properties": {
                    "artifact_id": { "type": "string", "description": "Optional slug id (1..=64 alnum/'-'/'_'); auto-generated when omitted." },
                    "id": { "type": "string", "description": "Alias for artifact_id." },
                    "title": { "type": "string", "description": format!("Artifact title (max {MAX_TITLE_BYTES} B).") },
                    "kind": {
                        "type": "string",
                        "enum": super::widget_schema::create_artifact_kind_enum(),
                        "description": "Use 'widget' for native KPIs/charts/tables/tabs/checklists, or 'mermaid', 'svg', or 'html' for diagrams and custom visual layouts instead of ASCII boxes."
                    },
                    "content": { "type": "string", "description": super::widget_schema::create_artifact_content_description() },
                    "summary": { "type": "string", "description": format!("Optional 1-line summary (max {MAX_SUMMARY_BYTES} B).") },
                    "language": { "type": "string", "description": "Optional language tag for code artifacts (e.g. rust, typescript, sql)." },
                    "actionable": { "type": "boolean", "description": "Mark executable plans as actionable." },
                    "open": { "type": "boolean", "description": "Open artifact in the right pane (default true)." }
                }
            }
        }),
        json!({
            "name": "sage_update_artifact",
            "description": "Publish the next immutable version (vN+1) of an existing chat artifact, preserving all earlier versions.",
            "annotations": { "destructiveHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["artifact_id", "content"],
                "additionalProperties": false,
                "properties": {
                    "artifact_id": { "type": "string", "description": "Existing artifact id." },
                    "id": { "type": "string", "description": "Alias for artifact_id." },
                    "content": { "type": "string", "description": format!("Full updated UTF-8 payload (max {MAX_CONTENT_BYTES} B).") },
                    "title": { "type": "string", "description": format!("Optional updated title (max {MAX_TITLE_BYTES} B).") },
                    "summary": { "type": "string", "description": format!("Optional updated summary (max {MAX_SUMMARY_BYTES} B).") },
                    "resolved_annotation_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional user annotation ids addressed by this revision."
                    }
                }
            }
        }),
        json!({
            "name": "sage_patch_artifact",
            "description": "Incrementally patch an existing chat artifact via exact find+replace and/or append to produce vN+1.",
            "annotations": { "destructiveHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["artifact_id"],
                "additionalProperties": false,
                "properties": {
                    "artifact_id": { "type": "string", "description": "Existing artifact id." },
                    "id": { "type": "string", "description": "Alias for artifact_id." },
                    "find": { "type": "string", "description": "Exact text to replace." },
                    "replace": { "type": "string", "description": "Replacement text." },
                    "append": { "type": "string", "description": "Text to append." },
                    "title": { "type": "string", "description": "Optional updated title." },
                    "summary": { "type": "string", "description": "Optional updated summary." },
                    "resolved_annotation_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional user annotation ids addressed by this patch."
                    }
                }
            }
        }),
        json!({
            "name": "sage_list_artifacts",
            "description": "List all artifacts in this chat with version numbers and unresolved user annotation counts.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": { "type": "object", "properties": {}, "additionalProperties": false }
        }),
        json!({
            "name": "sage_read_artifact",
            "description": "Read an artifact's content, version history, and unresolved user highlight annotations so you can address feedback.",
            "annotations": { "readOnlyHint": true, "destructiveHint": false, "openWorldHint": false },
            "inputSchema": {
                "type": "object",
                "required": ["artifact_id"],
                "additionalProperties": false,
                "properties": {
                    "artifact_id": { "type": "string", "description": "Artifact id to read." },
                    "id": { "type": "string", "description": "Alias for artifact_id." },
                    "version": { "type": "integer", "minimum": 1, "maximum": 200, "description": "Optional historical version (default latest)." }
                }
            }
        }),
    ]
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
            instructions: format!(
                "{SERVER_INSTRUCTIONS} {}",
                super::widget_schema::WIDGET_SERVER_INSTRUCTION
            ),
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
