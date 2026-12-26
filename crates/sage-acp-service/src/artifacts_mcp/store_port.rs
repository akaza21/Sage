use std::sync::{Arc, Mutex};

use sage_acp_core::{ArtifactCapability, ArtifactToolError, UnsavedArtifact};
use sage_core::artifacts::{
    ArtifactKind, ArtifactRecord, ArtifactSummary, CreateArtifactInput,
    MAX_ANNOTATIONS_PER_ARTIFACT, MAX_CONTENT_BYTES, UpdateArtifactInput,
};
use sage_core::error::AppError;
use sage_core::sync::lock;
use sage_core::time::now_millis;
use sage_db::artifacts::ArtifactStore;
use serde_json::Value;

use super::mcp::{
    ArtifactsMcpPort, CreateArtifactArgs, PatchArtifactArgs, ReadArtifactArgs, SavedArtifact,
    UpdateArtifactArgs, call_artifact_tool,
};
use super::sanitize::validate_artifact_payload;
use super::{ArtifactChange, ArtifactsNotice, ArtifactsNoticeSink};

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

    fn notify(&self, change: ArtifactChange) {
        let sink = lock(&self.notice_sink).clone();
        if let Some(sink) = sink {
            sink(ArtifactsNotice {
                project_id: self.project_id.clone(),
                chat_id: self.chat_id.clone(),
                change,
            });
        }
    }

    fn latest(&self, artifact_id: &str) -> Result<ArtifactRecord, ArtifactToolError> {
        self.store
            .read_artifact(&self.project_id, &self.chat_id, artifact_id, None)
            .map_err(map_store_error)
    }

    fn publish_version(
        &self,
        kind: ArtifactKind,
        args: UpdateArtifactArgs,
    ) -> Result<SavedArtifact, ArtifactToolError> {
        validate_artifact_payload(kind, &args.content)?;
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
        let record = self.latest(&args.artifact_id)?;
        self.notify(ArtifactChange::Saved {
            artifact_id: record.summary.id.clone(),
            version: record.summary.version,
        });
        Ok(saved_artifact(record))
    }

    fn resolve_annotations(
        &self,
        artifact_id: &str,
        ids: Option<Vec<String>>,
        now_ms: i64,
    ) -> Result<(), ArtifactToolError> {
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
    ) -> Result<SavedArtifact, ArtifactToolError> {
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
        self.notify(ArtifactChange::Saved {
            artifact_id: record.summary.id.clone(),
            version: record.summary.version,
        });
        Ok(saved_artifact(record))
    }

    fn update_artifact(
        &self,
        args: UpdateArtifactArgs,
    ) -> Result<SavedArtifact, ArtifactToolError> {
        let existing = self.latest(&args.artifact_id)?;
        self.publish_version(existing.summary.kind, args)
    }

    fn patch_artifact(&self, args: PatchArtifactArgs) -> Result<SavedArtifact, ArtifactToolError> {
        let existing = self.latest(&args.artifact_id)?;
        let patched = apply_patch(
            &existing.content,
            args.find.as_deref(),
            args.replace.as_deref(),
            args.append.as_deref(),
        )?;
        self.publish_version(
            existing.summary.kind,
            UpdateArtifactArgs {
                artifact_id: args.artifact_id,
                content: patched,
                title: args.title,
                summary: args.summary,
                resolved_annotation_ids: args.resolved_annotation_ids,
            },
        )
    }

    fn write_refused(&self) {
        self.notify(ArtifactChange::Refused);
    }

    fn list_artifacts(&self) -> Result<Vec<ArtifactSummary>, ArtifactToolError> {
        self.store
            .list_artifacts(&self.project_id, &self.chat_id)
            .map_err(map_store_error)
    }

    fn read_artifact(&self, args: ReadArtifactArgs) -> Result<ArtifactRecord, ArtifactToolError> {
        self.store
            .read_artifact(
                &self.project_id,
                &self.chat_id,
                &args.artifact_id,
                args.version,
            )
            .map_err(map_store_error)
    }
}

impl ArtifactCapability for StoreArtifactsPort {
    fn call(&self, tool_name: &str, arguments: Value) -> Result<Value, ArtifactToolError> {
        let arguments = if arguments.is_null() {
            serde_json::json!({})
        } else {
            arguments
        };
        call_artifact_tool(self, tool_name, arguments)
    }

    fn show_unsaved(&self, artifact: UnsavedArtifact) {
        self.notify(ArtifactChange::Writing(artifact));
    }

    fn patched_content(
        &self,
        artifact_id: &str,
        find: Option<&str>,
        replace: Option<&str>,
        append: Option<&str>,
    ) -> Option<String> {
        let current = self.latest(artifact_id).ok()?.content;
        apply_patch(&current, find, replace, append).ok()
    }
}

fn saved_artifact(record: ArtifactRecord) -> SavedArtifact {
    SavedArtifact {
        artifact_id: record.summary.id.clone(),
        id: record.summary.id,
        version: record.summary.version,
        title: record.summary.title,
        kind: record.summary.kind,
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
) -> Result<String, ArtifactToolError> {
    let has_find = find.is_some();
    let has_append = append.is_some_and(|text| !text.is_empty());
    if !has_find && !has_append {
        return Err(ArtifactToolError::InvalidParams(
            "sage_patch_artifact requires either 'find'+'replace' or non-empty 'append'".into(),
        ));
    }
    let mut content = current.to_owned();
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
    }
    if let Some(extra) = append.filter(|text| !text.is_empty()) {
        if !content.is_empty() && !content.ends_with('\n') && !extra.starts_with('\n') {
            content.push('\n');
        }
        content.push_str(extra);
    }
    if content.len() > MAX_CONTENT_BYTES {
        return Err(ArtifactToolError::Capacity(format!(
            "patched artifact content exceeds {MAX_CONTENT_BYTES} bytes"
        )));
    }
    Ok(content)
}

fn map_store_error(error: AppError) -> ArtifactToolError {
    match error {
        AppError::InvalidRequest(msg) => ArtifactToolError::InvalidParams(msg),
        AppError::ResourceLimit(msg) => ArtifactToolError::Capacity(msg),
        other => ArtifactToolError::Unavailable(other.to_string()),
    }
}
