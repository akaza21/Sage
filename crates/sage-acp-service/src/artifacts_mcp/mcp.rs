use std::fmt;
use std::sync::Arc;

use sage_acp_core::{
    ARTIFACT_MCP_FRAME_BYTES, ArtifactKindDto, ArtifactRecordDto, ArtifactSummaryDto,
    JsonRpcEnvelope,
};
use sage_core::artifacts::{MAX_CONTENT_BYTES, MAX_SUMMARY_BYTES, MAX_TITLE_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::ARTIFACTS_MCP_SERVER_NAME;

const SERVER_INSTRUCTIONS: &str = "Sage local Artifact tools. ALWAYS call sage_create_artifact with kind 'mermaid', 'svg', or 'html' for architecture, flow, sequence, ER, state, or UI diagrams instead of ASCII/Unicode text boxes, and use 'markdown', 'csv', 'code', 'image', 'audio', or 'video' for structured deliverables. HTML artifacts run offline with auto-synced Light/Dark CSS tokens (--sage-bg, --sage-surface, --sage-fg, --sage-muted, --sage-border, --sage-accent, --sage-success, --sage-warning, --sage-danger, --sage-chart-1..6, --sage-radius, --sage-font-sans, --sage-font-mono). Use sage_update_artifact or sage_patch_artifact to publish v2..vN revisions, and sage_list_artifacts / sage_read_artifact to inspect artifacts and unresolved user highlight annotations.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactsPortError {
    InvalidParams(String),
    Capacity(String),
    Unavailable(String),
}

impl fmt::Display for ArtifactsPortError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidParams(msg) | Self::Capacity(msg) | Self::Unavailable(msg) => {
                f.write_str(msg)
            }
        }
    }
}

impl std::error::Error for ArtifactsPortError {}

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
pub(crate) struct EmptyArtifactArgs {}

#[derive(Debug, Clone, Serialize)]
pub struct CreateArtifactResult {
    pub artifact_id: String,
    pub id: String,
    pub version: i64,
    pub title: String,
    pub kind: ArtifactKindDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    pub unresolved_annotation_count: usize,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct UpdateArtifactResult {
    pub artifact_id: String,
    pub id: String,
    pub version: i64,
    pub title: String,
    pub kind: ArtifactKindDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_path: Option<String>,
    pub unresolved_annotation_count: usize,
    pub updated_at: i64,
}

pub trait ArtifactsMcpPort: Send + Sync + 'static {
    fn create_artifact(
        &self,
        args: CreateArtifactArgs,
    ) -> Result<CreateArtifactResult, ArtifactsPortError>;
    fn update_artifact(
        &self,
        args: UpdateArtifactArgs,
    ) -> Result<UpdateArtifactResult, ArtifactsPortError>;
    fn patch_artifact(
        &self,
        args: PatchArtifactArgs,
    ) -> Result<UpdateArtifactResult, ArtifactsPortError>;
    fn list_artifacts(&self) -> Result<Vec<ArtifactSummaryDto>, ArtifactsPortError>;
    fn read_artifact(
        &self,
        args: ReadArtifactArgs,
    ) -> Result<ArtifactRecordDto, ArtifactsPortError>;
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
        if frame.len() > ARTIFACT_MCP_FRAME_BYTES {
            return Some(rpc_error(&Value::Null, -32600, "Frame exceeds limit"));
        }
        let value: Value = match serde_json::from_slice(frame) {
            Ok(v) => v,
            Err(_) => return Some(rpc_error(&Value::Null, -32700, "Invalid JSON")),
        };
        if JsonRpcEnvelope::is_notification(&value) {
            return None;
        }
        let envelope: JsonRpcEnvelope = match serde_json::from_value(value) {
            Ok(e) => e,
            Err(_) => return Some(rpc_error(&Value::Null, -32600, "Invalid request")),
        };
        if envelope.jsonrpc != "2.0" || (!envelope.id.is_string() && !envelope.id.is_number()) {
            return Some(rpc_error(&Value::Null, -32600, "Invalid JSON-RPC envelope"));
        }
        let result = match envelope.method.as_str() {
            "initialize" => json!({
                "protocolVersion": envelope.negotiated_protocol_version(),
                "capabilities": { "tools": {} },
                "serverInfo": { "name": ARTIFACTS_MCP_SERVER_NAME, "version": env!("CARGO_PKG_VERSION") },
                "instructions": format!("{SERVER_INSTRUCTIONS} {}", super::widget_schema::WIDGET_SERVER_INSTRUCTION)
            }),
            "ping" => json!({}),
            "tools/list" => json!({ "tools": artifacts_mcp_tools() }),
            "tools/call" => self.handle_tool_call(envelope.params),
            "resources/list" => json!({ "resources": [] }),
            "prompts/list" => json!({ "prompts": [] }),
            _ => return Some(rpc_error(&envelope.id, -32601, "Method not found")),
        };
        serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": envelope.id, "result": result})).ok()
    }

    fn handle_tool_call(&self, params: Value) -> Value {
        let (name, args) = match JsonRpcEnvelope::parse_tool_call_params(params) {
            Ok(parsed) => parsed,
            Err(err) => return tool_error(&err.to_string()),
        };
        let outcome: Result<Value, String> = match name.as_str() {
            "sage_create_artifact" => decode_tool(args, |a| self.port.create_artifact(a)),
            "sage_update_artifact" => decode_tool(args, |a| self.port.update_artifact(a)),
            "sage_patch_artifact" => decode_tool(args, |a| self.port.patch_artifact(a)),
            "sage_list_artifacts" => decode_tool(args, |_: EmptyArtifactArgs| {
                self.port
                    .list_artifacts()
                    .map(|artifacts| json!({ "artifacts": artifacts }))
            }),
            "sage_read_artifact" => decode_tool(args, |a| self.port.read_artifact(a)),
            _ => Err(format!("Unknown tool: {name}")),
        };
        match outcome {
            Ok(data) => json!({
                "content": [{"type": "text", "text": serde_json::to_string(&data).unwrap_or_default()}],
                "structuredContent": data,
                "isError": false
            }),
            Err(message) => tool_error(&message),
        }
    }
}

fn encode_tool<T: Serialize>(result: Result<T, ArtifactsPortError>) -> Result<Value, String> {
    result
        .map_err(|e| e.to_string())
        .and_then(|v| serde_json::to_value(v).map_err(|e| e.to_string()))
}

fn decode_tool<A: for<'de> Deserialize<'de>, T: Serialize>(
    args: Value,
    run: impl FnOnce(A) -> Result<T, ArtifactsPortError>,
) -> Result<Value, String> {
    let parsed =
        serde_json::from_value::<A>(args).map_err(|e| format!("Invalid arguments: {e}"))?;
    encode_tool(run(parsed))
}

fn tool_error(message: &str) -> Value {
    json!({
        "content": [{"type": "text", "text": message}],
        "isError": true
    })
}

fn rpc_error(id: &Value, code: i32, message: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message }
    }))
    .unwrap_or_default()
}
