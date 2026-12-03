use sage_core::error::AppError;
use sage_core::time::now_millis;
use sage_db::artifacts::{
    ArtifactKind, ArtifactStore, CreateArtifactInput, MAX_CONTENT_BYTES, UpdateArtifactInput,
};
use serde_json::{Value, json};

pub use super::schema::artifact_mcp_tools;
use super::stream::{compute_diff_focus, extract_active_block_excerpt};
use super::types::{
    ArtifactRecordDto, ArtifactStreamEventV1, ArtifactSummaryDto, CreateArtifactToolArgs,
    ListArtifactsToolArgs, PatchArtifactToolArgs, ReadArtifactToolArgs, UpdateArtifactToolArgs,
};

pub const ARTIFACT_MCP_FRAME_BYTES: usize = 600 * 1024;
pub const ARTIFACT_UPDATED_EVENT: &str = "artifact-updated-v1";
pub const ARTIFACT_STREAM_EVENT: &str = "artifact-stream-v1";

pub const ARTIFACT_TOOL_NAMES: [&str; 5] = [
    "sage_create_artifact",
    "sage_update_artifact",
    "sage_patch_artifact",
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

    fn emit_stream(&self, _event: ArtifactStreamEventV1) {}

    fn read_latest_content(&self, _artifact_id: &str) -> Option<String> {
        None
    }
}

pub fn is_artifact_tool(name: &str) -> bool {
    ARTIFACT_TOOL_NAMES.contains(&name)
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
            let active_section_offset = Some(record.content.len());
            let active_block_text = extract_active_block_excerpt(
                &record.content,
                record.content.len().saturating_sub(1),
            );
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
                    active_block_text,
                    active_section_offset,
                }),
            ))
        }
        "sage_update_artifact" => {
            let args: UpdateArtifactToolArgs = serde_json::from_value(arguments)
                .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
            let previous_content = store
                .read_artifact(project_id, chat_id, &args.id, None)
                .ok()
                .map(|r| r.content);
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
            record = apply_resolved_annotations(
                store,
                project_id,
                chat_id,
                &args.id,
                args.resolved_annotation_ids,
                now_ms,
                record,
            )?;
            let (offset, active_block_text) = match previous_content.as_deref() {
                Some(prev) => compute_diff_focus(prev, &record.content),
                None => (
                    record.content.len(),
                    extract_active_block_excerpt(
                        &record.content,
                        record.content.len().saturating_sub(1),
                    ),
                ),
            };
            let summary_dto: ArtifactSummaryDto = record.summary.clone().into();
            let result = mutation_result_json(
                &summary_dto,
                format!("Artifact updated to v{}.", summary_dto.version),
            );
            Ok((
                result,
                Some(ArtifactMutationEvent {
                    summary: summary_dto,
                    open: true,
                    is_new: false,
                    active_block_text,
                    active_section_offset: Some(offset),
                }),
            ))
        }
        "sage_patch_artifact" => {
            let args: PatchArtifactToolArgs = serde_json::from_value(arguments)
                .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
            let existing = store
                .read_artifact(project_id, chat_id, &args.id, None)
                .map_err(map_store_error)?;
            let (patched_content, active_offset, active_block_text) = apply_patch_content(
                &existing.content,
                args.find.as_deref(),
                args.replace.as_deref(),
                args.append.as_deref(),
            )?;
            let mut record = store
                .update_artifact(&UpdateArtifactInput {
                    project_id: project_id.to_owned(),
                    chat_id: chat_id.to_owned(),
                    turn_id,
                    id: args.id.clone(),
                    content: patched_content,
                    summary: args.summary,
                    title: args.title,
                    now_ms,
                })
                .map_err(map_store_error)?;
            record = apply_resolved_annotations(
                store,
                project_id,
                chat_id,
                &args.id,
                args.resolved_annotation_ids,
                now_ms,
                record,
            )?;
            let summary_dto: ArtifactSummaryDto = record.summary.clone().into();
            let result = mutation_result_json(
                &summary_dto,
                format!("Artifact patched to v{}.", summary_dto.version),
            );
            Ok((
                result,
                Some(ArtifactMutationEvent {
                    summary: summary_dto,
                    open: true,
                    is_new: false,
                    active_block_text,
                    active_section_offset: Some(active_offset),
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

fn mutation_result_json(summary: &ArtifactSummaryDto, message: String) -> Value {
    json!({
        "id": summary.id,
        "title": summary.title,
        "kind": summary.kind,
        "version": summary.version,
        "actionable": summary.actionable,
        "filePath": summary.file_path,
        "unresolvedAnnotationCount": summary.unresolved_annotation_count,
        "updatedAt": summary.updated_at,
        "message": message
    })
}

fn apply_resolved_annotations(
    store: &ArtifactStore,
    project_id: &str,
    chat_id: &str,
    artifact_id: &str,
    resolved_ids: Option<Vec<String>>,
    now_ms: i64,
    record: sage_db::artifacts::ArtifactRecord,
) -> Result<sage_db::artifacts::ArtifactRecord, ArtifactToolError> {
    let Some(ids) = resolved_ids else {
        return Ok(record);
    };
    if ids.is_empty() {
        return Ok(record);
    }
    for annotation_id in ids
        .into_iter()
        .take(sage_db::artifacts::MAX_ANNOTATIONS_PER_ARTIFACT)
    {
        store
            .set_annotation_resolved(
                project_id,
                chat_id,
                artifact_id,
                &annotation_id,
                true,
                now_ms,
            )
            .map_err(map_store_error)?;
    }
    store
        .read_artifact(project_id, chat_id, artifact_id, None)
        .map_err(map_store_error)
}

fn apply_patch_content(
    current: &str,
    find: Option<&str>,
    replace: Option<&str>,
    append: Option<&str>,
) -> Result<(String, usize, Option<String>), ArtifactToolError> {
    let has_find = find.is_some();
    let has_append = append.is_some_and(|text| !text.is_empty());
    if !has_find && !has_append {
        return Err(ArtifactToolError::InvalidParams(
            "sage_patch_artifact requires either 'find'+'replace' or non-empty 'append'".into(),
        ));
    }
    let mut content = current.to_owned();
    let mut focus_offset = content.len();
    let mut focus_end = content.len();
    if let Some(needle) = find {
        if needle.is_empty() {
            return Err(ArtifactToolError::InvalidParams(
                "'find' must not be empty".into(),
            ));
        }
        let replacement = replace.ok_or_else(|| {
            ArtifactToolError::InvalidParams("'replace' is required when 'find' is provided".into())
        })?;
        let pos = content.find(needle).ok_or_else(|| {
            ArtifactToolError::InvalidParams(
                "exact 'find' text was not found in the latest artifact version".into(),
            )
        })?;
        content.replace_range(pos..pos + needle.len(), replacement);
        focus_offset = pos;
        focus_end = pos + replacement.len();
    }
    if let Some(extra) = append.filter(|text| !text.is_empty()) {
        if !content.is_empty() && !content.ends_with('\n') && !extra.starts_with('\n') {
            content.push('\n');
        }
        if !has_find {
            focus_offset = content.len();
        }
        content.push_str(extra);
        focus_end = content.len();
    }
    if content.len() > MAX_CONTENT_BYTES {
        return Err(ArtifactToolError::Capacity(format!(
            "patched artifact content exceeds {MAX_CONTENT_BYTES} bytes"
        )));
    }
    let excerpt = extract_active_block_excerpt(&content, focus_end.saturating_sub(1))
        .or_else(|| extract_active_block_excerpt(&content, focus_offset));
    Ok((content, focus_offset, excerpt))
}

pub(crate) struct ArtifactMutationEvent {
    pub(crate) summary: ArtifactSummaryDto,
    pub(crate) open: bool,
    pub(crate) is_new: bool,
    pub(crate) active_block_text: Option<String>,
    pub(crate) active_section_offset: Option<usize>,
}
