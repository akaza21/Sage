use sage_core::error::AppError;
use sage_core::time::now_millis;
use sage_db::artifacts::{
    ArtifactKind, ArtifactStore, CreateArtifactInput, MAX_CONTENT_BYTES, MAX_SUMMARY_BYTES,
    MAX_TITLE_BYTES, UpdateArtifactInput,
};
use serde_json::{Value, json};

use super::types::{
    ArtifactRecordDto, ArtifactSummaryDto, CreateArtifactToolArgs, ListArtifactsToolArgs,
    ReadArtifactToolArgs, UpdateArtifactToolArgs,
};

pub const ARTIFACT_MCP_FRAME_BYTES: usize = 600 * 1024;
pub const ARTIFACT_UPDATED_EVENT: &str = "artifact-updated-v1";

pub const ARTIFACT_TOOL_NAMES: [&str; 4] = [
    "sage_create_artifact",
    "sage_update_artifact",
    "sage_read_artifact",
    "sage_list_artifacts",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtifactToolError {
    InvalidParams(String),
    Capacity(String),
    Unavailable(String),
}

pub trait ArtifactCapability: Send + Sync {
    fn call(&self, tool_name: &str, arguments: Value) -> Result<Value, ArtifactToolError>;
}

pub fn is_artifact_tool(name: &str) -> bool {
    ARTIFACT_TOOL_NAMES.contains(&name)
}

pub fn artifact_mcp_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "sage_create_artifact",
            "description": "Create a local rich artifact in Sage (markdown document/plan, mermaid diagram, or self-contained HTML interactive view). ALWAYS call sage_create_artifact instead of printing ASCII/Unicode box diagrams, raw flowchart art, or long multi-section walls of Markdown/plan text inline in chat replies.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {
                        "type": "string",
                        "description": "Optional stable artifact slug id (1..=64 chars: ASCII letters, digits, '-' or '_'). Omit to generate a UUID. Supplying an existing id of the same kind adds a new immutable version."
                    },
                    "title": {
                        "type": "string",
                        "description": format!("Short descriptive single-line title (max {MAX_TITLE_BYTES} bytes).")
                    },
                    "kind": {
                        "type": "string",
                        "enum": ["markdown", "diagram", "html"],
                        "description": "Artifact format: 'markdown' for rich plans/reports/docs, 'diagram' for Mermaid syntax graphs (flowchart/sequence/state/class/er/architecture), 'html' for self-contained sandboxed interactive previews."
                    },
                    "content": {
                        "type": "string",
                        "description": format!("Full UTF-8 artifact payload (max {MAX_CONTENT_BYTES} bytes / 512 KiB).")
                    },
                    "summary": {
                        "type": "string",
                        "description": format!("Concise 1-sentence summary shown on the compact chat card (max {MAX_SUMMARY_BYTES} bytes).")
                    },
                    "actionable": {
                        "type": "boolean",
                        "description": "Set true for executable implementation plans so Sage shows a Proceed button on the card."
                    },
                    "open": {
                        "type": "boolean",
                        "description": "Auto-open in the right artifact pane (defaults to true)."
                    }
                },
                "required": ["title", "kind", "content", "summary"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_update_artifact",
            "description": "Create a new immutable version (v+1) of an existing Sage artifact in the current chat. Preserves earlier versions for diffing.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Existing artifact id." },
                    "content": {
                        "type": "string",
                        "description": format!("Complete updated artifact payload (max {MAX_CONTENT_BYTES} bytes).")
                    },
                    "summary": {
                        "type": "string",
                        "description": format!("Optional updated 1-sentence summary (max {MAX_SUMMARY_BYTES} bytes).")
                    },
                    "title": {
                        "type": "string",
                        "description": format!("Optional updated title (max {MAX_TITLE_BYTES} bytes).")
                    },
                    "resolvedAnnotationIds": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional annotation ids addressed by this update to mark resolved."
                    }
                },
                "required": ["id", "content"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_read_artifact",
            "description": "Read a Sage artifact's latest (or requested) version content AND all unresolved user highlight annotations so you can address review feedback.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": "Artifact id." },
                    "version": { "type": "integer", "minimum": 1, "maximum": 20, "description": "Optional specific version number (defaults to latest)." }
                },
                "required": ["id"],
                "additionalProperties": false
            }
        }),
        json!({
            "name": "sage_list_artifacts",
            "description": "List all artifacts stored in the current chat, including current version numbers and unresolved user annotation counts.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        }),
    ]
}

pub(crate) fn map_store_error(error: AppError) -> ArtifactToolError {
    match error {
        AppError::InvalidRequest(msg) => ArtifactToolError::InvalidParams(msg),
        AppError::ResourceLimit(msg) => ArtifactToolError::Capacity(msg),
        other => ArtifactToolError::Unavailable(other.to_string()),
    }
}

pub(crate) fn execute_artifact_tool(
    store: &ArtifactStore,
    project_id: &str,
    chat_id: &str,
    turn_id: Option<String>,
    tool_name: &str,
    arguments: Value,
) -> Result<(Value, Option<ArtifactMutationEvent>), ArtifactToolError> {
    let now_ms = now_millis();
    match tool_name {
        "sage_create_artifact" => {
            let args: CreateArtifactToolArgs = serde_json::from_value(arguments)
                .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
            let kind = ArtifactKind::parse(&args.kind).map_err(map_store_error)?;
            let id = match args.id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(explicit) => explicit.to_owned(),
                None => uuid::Uuid::new_v4().to_string(),
            };
            let record = store
                .create_artifact(&CreateArtifactInput {
                    project_id: project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    turn_id,
                    id,
                    title: args.title,
                    kind,
                    content: args.content,
                    summary: args.summary,
                    actionable: args.actionable.unwrap_or(false),
                    now_ms,
                })
                .map_err(map_store_error)?;
            let open = args.open.unwrap_or(true);
            let is_new = record.summary.version == 1;
            let summary_dto: ArtifactSummaryDto = record.summary.clone().into();
            let result = json!({
                "id": summary_dto.id,
                "title": summary_dto.title,
                "kind": summary_dto.kind,
                "version": summary_dto.version,
                "actionable": summary_dto.actionable,
                "open": open,
                "filePath": summary_dto.file_path,
                "unresolvedAnnotationCount": summary_dto.unresolved_annotation_count,
                "updatedAt": summary_dto.updated_at,
                "message": "Artifact saved locally in Sage."
            });
            Ok((
                result,
                Some(ArtifactMutationEvent {
                    summary: summary_dto,
                    open,
                    is_new,
                }),
            ))
        }
        "sage_update_artifact" => {
            let args: UpdateArtifactToolArgs = serde_json::from_value(arguments)
                .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
            let mut record = store
                .update_artifact(&UpdateArtifactInput {
                    project_id: project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    turn_id,
                    id: args.id.clone(),
                    content: args.content,
                    summary: args.summary,
                    title: args.title,
                    now_ms,
                })
                .map_err(map_store_error)?;
            if let Some(resolve_ids) = args.resolved_annotation_ids {
                for annotation_id in resolve_ids
                    .into_iter()
                    .take(sage_db::artifacts::MAX_ANNOTATIONS_PER_ARTIFACT)
                {
                    store
                        .set_annotation_resolved(
                            project_id,
                            chat_id,
                            &args.id,
                            &annotation_id,
                            true,
                            now_ms,
                        )
                        .map_err(map_store_error)?;
                }
                record = store
                    .read_artifact(project_id, chat_id, &args.id, None)
                    .map_err(map_store_error)?;
            }
            let summary_dto: ArtifactSummaryDto = record.summary.clone().into();
            let result = json!({
                "id": summary_dto.id,
                "title": summary_dto.title,
                "kind": summary_dto.kind,
                "version": summary_dto.version,
                "actionable": summary_dto.actionable,
                "filePath": summary_dto.file_path,
                "unresolvedAnnotationCount": summary_dto.unresolved_annotation_count,
                "updatedAt": summary_dto.updated_at,
                "message": format!("Artifact updated to v{}.", summary_dto.version)
            });
            Ok((
                result,
                Some(ArtifactMutationEvent {
                    summary: summary_dto,
                    open: true,
                    is_new: false,
                }),
            ))
        }
        "sage_read_artifact" => {
            let args: ReadArtifactToolArgs = serde_json::from_value(arguments)
                .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
            let record = store
                .read_artifact(project_id, chat_id, &args.id, args.version)
                .map_err(map_store_error)?;
            let dto: ArtifactRecordDto = record.into();
            Ok((
                serde_json::to_value(dto)
                    .map_err(|err| ArtifactToolError::Unavailable(err.to_string()))?,
                None,
            ))
        }
        "sage_list_artifacts" => {
            let _args: ListArtifactsToolArgs = serde_json::from_value(arguments)
                .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
            let items: Vec<ArtifactSummaryDto> = store
                .list_artifacts(project_id, chat_id)
                .map_err(map_store_error)?
                .into_iter()
                .map(Into::into)
                .collect();
            Ok((json!({ "artifacts": items }), None))
        }
        _ => Err(ArtifactToolError::InvalidParams(format!(
            "unknown artifact tool '{tool_name}'"
        ))),
    }
}

pub(crate) struct ArtifactMutationEvent {
    pub(crate) summary: ArtifactSummaryDto,
    pub(crate) open: bool,
    pub(crate) is_new: bool,
}
