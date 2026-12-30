use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use sage_acp_core::{
    ArtifactCapability, ArtifactToolError, UnsavedArtifact, artifact_slug, normalize_artifact_title,
};
use sage_core::artifacts::{
    ArtifactKind, ArtifactRecord, ArtifactSummary, CreateArtifactInput,
    MAX_ANNOTATIONS_PER_ARTIFACT, MAX_ARTIFACT_ID_BYTES, MAX_CONTENT_BYTES, UpdateArtifactInput,
};
use sage_core::error::AppError;
use sage_core::sync::lock;
use sage_core::time::now_millis;
use sage_db::artifacts::ArtifactStore;
use serde_json::Value;

use super::mcp::{
    ArtifactsMcpPort, CreateArtifactArgs, PatchArtifactArgs, PublishFileArtifactArgs,
    ReadArtifactArgs, SavedArtifact, UpdateArtifactArgs, call_artifact_tool,
};
use super::publish_file::build_file_artifact_input;
use super::sanitize::validate_artifact_payload;
use super::{ArtifactChange, ArtifactsNotice, ArtifactsNoticeSink};

const MAX_PATCH_EDITS: usize = 64;

pub type ActiveTurnResolver = Arc<dyn Fn() -> Option<String> + Send + Sync>;
pub type ProjectRootsResolver = Arc<dyn Fn(&str) -> Vec<(String, PathBuf)> + Send + Sync>;

pub struct StoreArtifactsPort {
    store: ArtifactStore,
    project_id: String,
    chat_id: String,
    notice_sink: Arc<Mutex<Option<ArtifactsNoticeSink>>>,
    turn_id_resolver: Option<ActiveTurnResolver>,
    roots_resolver: Option<ProjectRootsResolver>,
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
            turn_id_resolver: None,
            roots_resolver: None,
        }
    }

    pub fn with_roots_resolver(mut self, resolver: ProjectRootsResolver) -> Self {
        self.roots_resolver = Some(resolver);
        self
    }

    pub fn with_turn_id_resolver(mut self, resolver: ActiveTurnResolver) -> Self {
        self.turn_id_resolver = Some(resolver);
        self
    }

    fn active_turn_id(&self) -> Option<String> {
        self.turn_id_resolver.as_ref()?()
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
    }

    fn resolve_or_derive_id(
        &self,
        kind: ArtifactKind,
        title: &str,
    ) -> Result<String, ArtifactToolError> {
        let target = normalize_artifact_title(title);
        let slug = artifact_slug(title, MAX_ARTIFACT_ID_BYTES);
        let slug_lossless = !slug.is_empty()
            && target.len() <= MAX_ARTIFACT_ID_BYTES
            && target.chars().all(|c| {
                c.is_ascii_alphanumeric() || c.is_ascii_whitespace() || matches!(c, '-' | '_')
            });
        let existing = self.list_artifacts()?;
        if let Some(hit) = existing.iter().find(|a| {
            a.kind == kind
                && (normalize_artifact_title(&a.title) == target || (slug_lossless && a.id == slug))
        }) {
            return Ok(hit.id.clone());
        }
        let with_tail = |root: &str, tail: &str| {
            let cap = MAX_ARTIFACT_ID_BYTES.saturating_sub(tail.len());
            format!(
                "{}{tail}",
                root[..root.len().min(cap)].trim_end_matches('-')
            )
        };
        let base = if slug_lossless {
            slug
        } else {
            let pfx = if slug.is_empty() {
                kind.as_str()
            } else {
                slug.as_str()
            };
            let hash = target.bytes().fold(0x811c_9dc5u32, |h, b| {
                (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
            });
            with_tail(pfx, &format!("-{hash:08x}"))
        };
        let mut candidate = base.clone();
        for tail in
            std::iter::once(format!("-{}", kind.as_str())).chain((2..=256).map(|n| format!("-{n}")))
        {
            if !existing.iter().any(|a| a.id == candidate) {
                return Ok(candidate);
            }
            candidate = with_tail(&base, &tail);
        }
        Ok(candidate)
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
                turn_id: self.active_turn_id(),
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
            None => self.resolve_or_derive_id(kind, &args.title)?,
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
                turn_id: self.active_turn_id(),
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
        let raw_edits = args.edits.as_deref().unwrap_or(&[]);
        let mut edits: Vec<(&str, &str)> = raw_edits
            .iter()
            .map(|e| (e.find.as_str(), e.replace.as_str()))
            .collect();
        if let Some(find) = args.find.as_deref() {
            let err = || {
                ArtifactToolError::InvalidParams(
                    "'replace' is required when 'find' is provided".into(),
                )
            };
            edits.push((find, args.replace.as_deref().ok_or_else(err)?));
        }
        let content = apply_patch(&existing.content, &edits, args.append.as_deref())?;
        self.publish_version(
            existing.summary.kind,
            UpdateArtifactArgs {
                artifact_id: args.artifact_id,
                content,
                title: args.title,
                summary: args.summary,
                resolved_annotation_ids: args.resolved_annotation_ids,
            },
        )
    }

    fn publish_file_artifact(
        &self,
        args: PublishFileArtifactArgs,
    ) -> Result<SavedArtifact, ArtifactToolError> {
        let roots = self
            .roots_resolver
            .as_ref()
            .map(|r| r(&self.project_id))
            .unwrap_or_default();
        if roots.is_empty() {
            return Err(ArtifactToolError::Unavailable(
                "project has no workspace root".into(),
            ));
        }
        let input = build_file_artifact_input(
            &self.store,
            &self.project_id,
            &self.chat_id,
            self.active_turn_id(),
            &roots,
            args,
        )?;
        let record = self.store.create_artifact(&input).map_err(|err| {
            if matches!(
                input.kind,
                ArtifactKind::Image | ArtifactKind::Audio | ArtifactKind::Video
            ) && let Some(m) = sage_core::artifacts::ArtifactMediaManifest::parse(&input.content)
                && let (Some(sha), Some(ext)) = (m.sha256.as_deref(), m.ext.as_deref())
            {
                let _ = self.store.prune_unreferenced_blob(sha, ext);
            }
            map_store_error(err)
        })?;
        self.notify(ArtifactChange::Saved {
            artifact_id: record.summary.id.clone(),
            version: record.summary.version,
        });
        Ok(saved_artifact(record))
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
        edits: &[(&str, &str)],
        append: Option<&str>,
    ) -> Option<String> {
        apply_patch(&self.latest(artifact_id).ok()?.content, edits, append).ok()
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
    edits: &[(&str, &str)],
    append: Option<&str>,
) -> Result<String, ArtifactToolError> {
    let invalid = |msg: &str| ArtifactToolError::InvalidParams(msg.into());
    if edits.len() > MAX_PATCH_EDITS {
        return Err(ArtifactToolError::Capacity(format!(
            "sage_patch_artifact accepts at most {MAX_PATCH_EDITS} edits"
        )));
    }
    let extra = append.filter(|t| !t.is_empty());
    if edits.is_empty() && extra.is_none() {
        return Err(invalid(
            "sage_patch_artifact requires 'edits', 'find'+'replace', or non-empty 'append'",
        ));
    }
    let mut content = current.to_owned();
    for &(needle, replacement) in edits {
        if needle.is_empty() {
            return Err(invalid("'find' must not be empty"));
        }
        let pos = content.find(needle).ok_or_else(|| {
            invalid("exact 'find' text was not found in the latest artifact version")
        })?;
        content.replace_range(pos..pos + needle.len(), replacement);
    }
    if let Some(extra) = extra {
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
