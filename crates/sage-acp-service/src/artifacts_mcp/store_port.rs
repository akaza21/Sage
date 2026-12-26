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
    CreateArtifactArgs, PatchArtifactArgs, ReadArtifactArgs, SavedArtifact, UpdateArtifactArgs,
    call_artifact_tool,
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
        let resolved = args.resolved_annotation_ids.unwrap_or_default();
        for annotation_id in resolved.iter().take(MAX_ANNOTATIONS_PER_ARTIFACT) {
            self.store
                .set_annotation_resolved(
                    &self.project_id,
                    &self.chat_id,
                    &args.artifact_id,
                    annotation_id,
                    true,
                    now_ms,
                )
                .map_err(map_store_error)?;
        }
        Ok(self.saved(self.latest(&args.artifact_id)?))
    }

    fn saved(&self, record: ArtifactRecord) -> SavedArtifact {
        let summary = record.summary;
        self.notify(ArtifactChange::Saved {
            artifact_id: summary.id.clone(),
            version: summary.version,
        });
        SavedArtifact {
            artifact_id: summary.id.clone(),
            id: summary.id,
            version: summary.version,
            title: summary.title,
            kind: summary.kind,
            language: summary.language,
            summary: summary.summary,
            file_path: summary.file_path,
            unresolved_annotation_count: summary.unresolved_annotation_count,
            updated_at: summary.updated_at,
        }
    }
}

fn given(text: Option<&String>) -> Option<&str> {
    text.map(|text| text.trim()).filter(|text| !text.is_empty())
}

impl StoreArtifactsPort {
    pub(super) fn create_artifact(
        &self,
        args: CreateArtifactArgs,
    ) -> Result<SavedArtifact, ArtifactToolError> {
        let kind = ArtifactKind::parse(&args.kind).map_err(map_store_error)?;
        validate_artifact_payload(kind, &args.content)?;
        let id = given(args.artifact_id.as_ref())
            .map_or_else(|| uuid::Uuid::new_v4().to_string(), str::to_owned);
        let summary = given(args.summary.as_ref())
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
        Ok(self.saved(record))
    }

    pub(super) fn update_artifact(
        &self,
        args: UpdateArtifactArgs,
    ) -> Result<SavedArtifact, ArtifactToolError> {
        let existing = self.latest(&args.artifact_id)?;
        self.publish_version(existing.summary.kind, args)
    }

    pub(super) fn patch_artifact(
        &self,
        args: PatchArtifactArgs,
    ) -> Result<SavedArtifact, ArtifactToolError> {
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

    pub(super) fn write_refused(&self) {
        self.notify(ArtifactChange::Refused);
    }

    pub(super) fn list_artifacts(&self) -> Result<Vec<ArtifactSummary>, ArtifactToolError> {
        self.store
            .list_artifacts(&self.project_id, &self.chat_id)
            .map_err(map_store_error)
    }

    pub(super) fn read_artifact(
        &self,
        args: ReadArtifactArgs,
    ) -> Result<ArtifactRecord, ArtifactToolError> {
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

fn apply_patch(
    current: &str,
    find: Option<&str>,
    replace: Option<&str>,
    append: Option<&str>,
) -> Result<String, ArtifactToolError> {
    let invalid = |message: &str| ArtifactToolError::InvalidParams(message.into());
    let append = append.filter(|text| !text.is_empty());
    if find.is_none() && append.is_none() {
        return Err(invalid(
            "sage_patch_artifact requires either 'find'+'replace' or non-empty 'append'",
        ));
    }
    let mut content = current.to_owned();
    if let Some(needle) = find {
        if needle.is_empty() {
            return Err(invalid("'find' must not be empty"));
        }
        let replacement =
            replace.ok_or_else(|| invalid("'replace' is required when 'find' is provided"))?;
        let pos = content.find(needle).ok_or_else(|| {
            invalid("exact 'find' text was not found in the latest artifact version")
        })?;
        content.replace_range(pos..pos + needle.len(), replacement);
    }
    if let Some(extra) = append {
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
