use std::sync::{Arc, Mutex};

use sage_acp_core::{ArtifactCapability, ArtifactRecordDto, ArtifactSummaryDto, ArtifactToolError};
use sage_core::artifacts::{
    ArtifactKind, CreateArtifactInput, MAX_ANNOTATIONS_PER_ARTIFACT, MAX_CONTENT_BYTES,
    UpdateArtifactInput,
};
use sage_core::error::AppError;
use sage_core::time::now_millis;
use sage_db::artifacts::ArtifactStore;
use serde_json::Value;

use super::mcp::{
    ArtifactsMcpPort, ArtifactsPortError, CreateArtifactArgs, CreateArtifactResult,
    EmptyArtifactArgs, PatchArtifactArgs, ReadArtifactArgs, UpdateArtifactArgs,
    UpdateArtifactResult,
};
use super::sanitize::validate_artifact_payload;
use super::{ArtifactsChangedNotice, ArtifactsNoticeSink};

pub struct StoreArtifactsPort {
    store: ArtifactStore,
    project_id: String,
    chat_id: String,
    notice_sink: Arc<Mutex<Option<ArtifactsNoticeSink>>>,
}

impl StoreArtifactsPort {
    pub fn new(
        store: ArtifactStore,
        project_id: impl Into<String>,
        chat_id: impl Into<String>,
        notice_sink: Arc<Mutex<Option<ArtifactsNoticeSink>>>,
    ) -> Self {
        Self {
            store,
            project_id: project_id.into(),
            chat_id: chat_id.into(),
            notice_sink,
        }
    }

    fn emit_changed(&self, artifact_id: &str, version: i64) {
        let sink = self
            .notice_sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if let Some(sink) = sink {
            sink(ArtifactsChangedNotice {
                project_id: self.project_id.clone(),
                chat_id: self.chat_id.clone(),
                artifact_id: artifact_id.to_owned(),
                version,
            });
        }
    }

    fn resolve_annotations(
        &self,
        artifact_id: &str,
        ids: Option<Vec<String>>,
        now_ms: i64,
    ) -> Result<(), ArtifactsPortError> {
        let Some(ids) = ids else {
            return Ok(());
        };
        for annotation_id in ids.into_iter().take(MAX_ANNOTATIONS_PER_ARTIFACT) {
            self.store
                .set_annotation_resolved(
                    &self.project_id,
                    &self.chat_id,
                    artifact_id,
                    &annotation_id,
                    true,
                    now_ms,
                )
                .map_err(map_store_error)?;
        }
        Ok(())
    }
}

impl ArtifactsMcpPort for StoreArtifactsPort {
    fn create_artifact(
        &self,
        args: CreateArtifactArgs,
    ) -> Result<CreateArtifactResult, ArtifactsPortError> {
        let kind = ArtifactKind::parse(&args.kind).map_err(map_store_error)?;
        validate_artifact_payload(kind, &args.content)?;
        let id = match args
            .artifact_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(explicit) => explicit.to_owned(),
            None => uuid::Uuid::new_v4().to_string(),
        };
        let summary = args
            .summary
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(args.title.trim())
            .to_owned();
        let record = self
            .store
            .create_artifact(&CreateArtifactInput {
                project_id: self.project_id.clone(),
                chat_id: self.chat_id.clone(),
                turn_id: None,
                id,
                title: args.title,
                kind,
                language: args.language,
                content: args.content,
                summary,
                actionable: args.actionable.unwrap_or(false),
                now_ms: now_millis(),
            })
            .map_err(map_store_error)?;
        self.emit_changed(&record.summary.id, record.summary.version);
        Ok(CreateArtifactResult {
            artifact_id: record.summary.id.clone(),
            id: record.summary.id,
            version: record.summary.version,
            title: record.summary.title,
            kind: record.summary.kind.into(),
            language: record.summary.language,
            summary: record.summary.summary,
            file_path: record.summary.file_path,
            unresolved_annotation_count: record.summary.unresolved_annotation_count,
            updated_at: record.summary.updated_at,
        })
    }

    fn update_artifact(
        &self,
        args: UpdateArtifactArgs,
    ) -> Result<UpdateArtifactResult, ArtifactsPortError> {
        let existing = self
            .store
            .read_artifact(&self.project_id, &self.chat_id, &args.artifact_id, None)
            .map_err(map_store_error)?;
        validate_artifact_payload(existing.summary.kind, &args.content)?;
        let now_ms = now_millis();
        self.store
            .update_artifact(&UpdateArtifactInput {
                project_id: self.project_id.clone(),
                chat_id: self.chat_id.clone(),
                turn_id: None,
                id: args.artifact_id.clone(),
                content: args.content,
                summary: args.summary,
                title: args.title,
                now_ms,
            })
            .map_err(map_store_error)?;
        self.resolve_annotations(&args.artifact_id, args.resolved_annotation_ids, now_ms)?;
        let record = self
            .store
            .read_artifact(&self.project_id, &self.chat_id, &args.artifact_id, None)
            .map_err(map_store_error)?;
        self.emit_changed(&record.summary.id, record.summary.version);
        Ok(to_update_result(record))
    }

    fn patch_artifact(
        &self,
        args: PatchArtifactArgs,
    ) -> Result<UpdateArtifactResult, ArtifactsPortError> {
        let existing = self
            .store
            .read_artifact(&self.project_id, &self.chat_id, &args.artifact_id, None)
            .map_err(map_store_error)?;
        let patched = apply_patch(
            &existing.content,
            args.find.as_deref(),
            args.replace.as_deref(),
            args.append.as_deref(),
        )?;
        validate_artifact_payload(existing.summary.kind, &patched)?;
        let now_ms = now_millis();
        self.store
            .update_artifact(&UpdateArtifactInput {
                project_id: self.project_id.clone(),
                chat_id: self.chat_id.clone(),
                turn_id: None,
                id: args.artifact_id.clone(),
                content: patched,
                summary: args.summary,
                title: args.title,
                now_ms,
            })
            .map_err(map_store_error)?;
        self.resolve_annotations(&args.artifact_id, args.resolved_annotation_ids, now_ms)?;
        let record = self
            .store
            .read_artifact(&self.project_id, &self.chat_id, &args.artifact_id, None)
            .map_err(map_store_error)?;
        self.emit_changed(&record.summary.id, record.summary.version);
        Ok(to_update_result(record))
    }

    fn list_artifacts(&self) -> Result<Vec<ArtifactSummaryDto>, ArtifactsPortError> {
        self.store
            .list_artifacts(&self.project_id, &self.chat_id)
            .map_err(map_store_error)
            .map(|items| items.into_iter().map(Into::into).collect())
    }

    fn read_artifact(
        &self,
        args: ReadArtifactArgs,
    ) -> Result<ArtifactRecordDto, ArtifactsPortError> {
        self.store
            .read_artifact(
                &self.project_id,
                &self.chat_id,
                &args.artifact_id,
                args.version,
            )
            .map_err(map_store_error)
            .map(Into::into)
    }
}

impl ArtifactCapability for StoreArtifactsPort {
    fn call(&self, tool_name: &str, arguments: Value) -> Result<Value, ArtifactToolError> {
        let arguments = if arguments.is_null() {
            serde_json::json!({})
        } else {
            arguments
        };
        match tool_name {
            "sage_create_artifact" => {
                let args: CreateArtifactArgs = serde_json::from_value(arguments)
                    .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
                let res = self.create_artifact(args).map_err(map_cap_error)?;
                serde_json::to_value(res)
                    .map_err(|err| ArtifactToolError::Unavailable(err.to_string()))
            }
            "sage_update_artifact" => {
                let args: UpdateArtifactArgs = serde_json::from_value(arguments)
                    .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
                let res = self.update_artifact(args).map_err(map_cap_error)?;
                serde_json::to_value(res)
                    .map_err(|err| ArtifactToolError::Unavailable(err.to_string()))
            }
            "sage_patch_artifact" => {
                let args: PatchArtifactArgs = serde_json::from_value(arguments)
                    .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
                let res = self.patch_artifact(args).map_err(map_cap_error)?;
                serde_json::to_value(res)
                    .map_err(|err| ArtifactToolError::Unavailable(err.to_string()))
            }
            "sage_list_artifacts" => {
                let _: EmptyArtifactArgs = serde_json::from_value(arguments)
                    .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
                let items = self.list_artifacts().map_err(map_cap_error)?;
                Ok(serde_json::json!({ "artifacts": items }))
            }
            "sage_read_artifact" => {
                let args: ReadArtifactArgs = serde_json::from_value(arguments)
                    .map_err(|err| ArtifactToolError::InvalidParams(err.to_string()))?;
                let rec = self.read_artifact(args).map_err(map_cap_error)?;
                serde_json::to_value(rec)
                    .map_err(|err| ArtifactToolError::Unavailable(err.to_string()))
            }
            _ => Err(ArtifactToolError::InvalidParams(format!(
                "unknown artifact tool '{tool_name}'"
            ))),
        }
    }

    fn read_latest_content(&self, artifact_id: &str) -> Option<String> {
        self.store
            .read_artifact(&self.project_id, &self.chat_id, artifact_id, None)
            .ok()
            .map(|r| r.content)
    }
}

fn to_update_result(record: sage_core::artifacts::ArtifactRecord) -> UpdateArtifactResult {
    UpdateArtifactResult {
        artifact_id: record.summary.id.clone(),
        id: record.summary.id,
        version: record.summary.version,
        title: record.summary.title,
        kind: record.summary.kind.into(),
        language: record.summary.language,
        summary: record.summary.summary,
        file_path: record.summary.file_path,
        unresolved_annotation_count: record.summary.unresolved_annotation_count,
        updated_at: record.summary.updated_at,
    }
}

fn apply_patch(
    current: &str,
    find: Option<&str>,
    replace: Option<&str>,
    append: Option<&str>,
) -> Result<String, ArtifactsPortError> {
    let has_find = find.is_some();
    let has_append = append.is_some_and(|text| !text.is_empty());
    if !has_find && !has_append {
        return Err(ArtifactsPortError::InvalidParams(
            "sage_patch_artifact requires either 'find'+'replace' or non-empty 'append'".into(),
        ));
    }
    let mut content = current.to_owned();
    if let Some(needle) = find {
        if needle.is_empty() {
            return Err(ArtifactsPortError::InvalidParams(
                "'find' must not be empty".into(),
            ));
        }
        let replacement = replace.ok_or_else(|| {
            ArtifactsPortError::InvalidParams(
                "'replace' is required when 'find' is provided".into(),
            )
        })?;
        let pos = content.find(needle).ok_or_else(|| {
            ArtifactsPortError::InvalidParams(
                "exact 'find' text was not found in the latest artifact version".into(),
            )
        })?;
        content.replace_range(pos..pos + needle.len(), replacement);
    }
    if let Some(extra) = append.filter(|text| !text.is_empty()) {
        if !content.is_empty() && !content.ends_with('\n') && !extra.starts_with('\n') {
            content.push('\n');
        }
        content.push_str(extra);
    }
    if content.len() > MAX_CONTENT_BYTES {
        return Err(ArtifactsPortError::Capacity(format!(
            "patched artifact content exceeds {MAX_CONTENT_BYTES} bytes"
        )));
    }
    Ok(content)
}

fn map_store_error(error: AppError) -> ArtifactsPortError {
    match error {
        AppError::InvalidRequest(msg) => ArtifactsPortError::InvalidParams(msg),
        AppError::ResourceLimit(msg) => ArtifactsPortError::Capacity(msg),
        other => ArtifactsPortError::Unavailable(other.to_string()),
    }
}

fn map_cap_error(error: ArtifactsPortError) -> ArtifactToolError {
    match error {
        ArtifactsPortError::InvalidParams(msg) => ArtifactToolError::InvalidParams(msg),
        ArtifactsPortError::Capacity(msg) => ArtifactToolError::Capacity(msg),
        ArtifactsPortError::Unavailable(msg) => ArtifactToolError::Unavailable(msg),
    }
}
