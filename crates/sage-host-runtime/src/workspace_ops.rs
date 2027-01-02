//! Bounded workspace listing, file reads, and `sage-editor` persistence operations.

mod editor_io;

use std::path::Path;

use sage_core::error::{AppError, AppResult};
use sage_db::database::Database;
use sage_domain::editor::{
    BufferRebaseRequest, BufferSnapshotAck, BufferSnapshotRequest, DocumentVersion, EditorDocument,
    EditorSaveResult, PersistedEditorBuffer, ReplaceRecord, TextFile,
};
use sage_domain::resource::ResourceRef;
use sage_editor::{
    DiskBaseline, DiskFileStat, EditorPersistence, SaveFormatOptions, open_document_with_stat,
    open_untitled, read_disk_baseline, stat_disk_file, version_on_disk,
};
use sage_workbench_store::{
    EditorBufferStore, EditorValue, ProjectRegistryStore, ReplaceRecordStore,
};
use sage_workspace::Workspace;

use crate::editor_open_cache::CleanStatRecord;
use crate::local_engine::LocalHostEngine;

pub const MAX_EXPLORER_ENTRIES: usize = 500;
pub const MAX_SEARCH_MATCHES: usize = sage_workspace::search::types::MAX_SEARCH_RESULTS;
pub const MAX_GIT_CHANGES: usize = sage_git::MAX_STATUS_CHANGES;

pub(crate) struct DbEditorStore<'a>(pub(crate) &'a Database);

impl EditorPersistence for DbEditorStore<'_> {
    fn editor_buffer(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<PersistedEditorBuffer>> {
        self.0.editor_buffer(project_id, resource)
    }

    fn dirty_editor_buffers(
        &self,
        project_id: &str,
        root_id: Option<&str>,
    ) -> AppResult<Vec<PersistedEditorBuffer>> {
        self.0.dirty_editor_buffers(project_id, root_id)
    }

    fn persist_editor_buffer(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
        buffer_fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck> {
        self.0
            .persist_editor_buffer(project_id, request, &request.content, buffer_fingerprint)
    }

    fn rebase_editor_buffer(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
        buffer_fingerprint: &str,
    ) -> AppResult<BufferSnapshotAck> {
        self.0
            .rebase_editor_buffer(project_id, request, &request.content, buffer_fingerprint)
    }

    fn apply_clean_editor_snapshot(
        &self,
        project_id: &str,
        request: &BufferSnapshotRequest,
    ) -> AppResult<BufferSnapshotAck> {
        self.0.apply_clean_editor_snapshot(project_id, request)
    }

    fn set_editor_pending_temp(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        temp_path: &str,
    ) -> AppResult<()> {
        self.0
            .set_editor_pending_temp(project_id, resource, temp_path)
    }

    fn clear_editor_pending_temp(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.0.clear_editor_pending_temp(project_id, resource)
    }

    fn delete_editor_buffer(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.0.delete_editor_buffer(project_id, resource)
    }

    fn record_replace_in_progress(
        &self,
        project_id: &str,
        buffer: &PersistedEditorBuffer,
    ) -> AppResult<()> {
        self.0.record_replace_in_progress(project_id, buffer)
    }

    fn delete_replace_record(&self, project_id: &str, record: &ReplaceRecord) -> AppResult<()> {
        self.0.delete_replace_record(project_id, record)
    }

    fn neutralize_replace_record(
        &self,
        project_id: &str,
        record: &ReplaceRecord,
        original: &str,
        original_fingerprint: &str,
    ) -> AppResult<()> {
        self.0
            .neutralize_replace_record(project_id, record, original, original_fingerprint)
    }

    fn keep_replace_as_unsaved(&self, project_id: &str, record: &ReplaceRecord) -> AppResult<()> {
        self.0.keep_replace_as_unsaved(project_id, record)
    }
}

impl LocalHostEngine {
    pub fn workspace_for_root(&self, project_id: &str, root_id: &str) -> AppResult<Workspace> {
        self.ensure_root_save_recovery(project_id, root_id);
        self.workspace_for_root_raw(project_id, root_id)
    }

    pub(crate) fn workspace_for_root_raw(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<Workspace> {
        let roots = self.database().root_records(project_id)?;
        let record = roots
            .into_iter()
            .find(|r| r.id == root_id)
            .ok_or_else(|| AppError::InvalidRequest("root does not belong to project".into()))?;
        Workspace::open(project_id, &record.id, Path::new(&record.absolute_path))
    }

    pub fn primary_workspace(&self, project_id: &str) -> AppResult<Workspace> {
        let roots = self.database().root_records(project_id)?;
        let first = roots
            .first()
            .ok_or_else(|| AppError::InvalidRequest("project has no roots".into()))?;
        Workspace::open(project_id, &first.id, Path::new(&first.absolute_path))
    }

    pub fn read_text_file(&self, project_id: &str, resource: &ResourceRef) -> AppResult<TextFile> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        workspace.read_text_file(resource)
    }

    pub fn project_root_path(&self, project_id: &str, root_id: &str) -> Option<std::path::PathBuf> {
        let roots = self.database().root_records(project_id).ok()?;
        roots
            .into_iter()
            .find(|r| r.id == root_id)
            .map(|r| r.absolute_path)
    }

    pub fn missing_project_folder(&self, project_id: &str) -> Option<std::path::PathBuf> {
        let roots = self.database().root_records(project_id).ok()?;
        let gone = |path: &std::path::Path| matches!(path.try_exists(), Ok(false));
        let mut folders = roots.into_iter().map(|root| root.absolute_path);
        let first = folders.next().filter(|folder| gone(folder))?;
        folders.all(|folder| gone(&folder)).then_some(first)
    }

    pub fn resolve_resource_path_checked(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        allow_root: bool,
    ) -> AppResult<(std::path::PathBuf, u64)> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let relative = workspace.validate_resource(resource, allow_root)?;
        let path = if relative.is_empty() {
            workspace.root().to_path_buf()
        } else {
            workspace.resolve_existing_file(&relative)?
        };
        let len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        Ok((path, len))
    }

    pub fn read_image_file(&self, project_id: &str, resource: &ResourceRef) -> AppResult<Vec<u8>> {
        use std::io::Read as _;
        const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024;
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let relative = workspace.validate_resource(resource, false)?;
        let path = workspace.resolve_existing_file(&relative)?;
        let file = std::fs::File::open(&path)
            .map_err(|err| AppError::InvalidRequest(format!("Read image failed: {err}")))?;
        let mut bytes = Vec::new();
        file.take(MAX_IMAGE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|err| AppError::InvalidRequest(format!("Read image failed: {err}")))?;
        if bytes.len() as u64 > MAX_IMAGE_BYTES {
            return Err(AppError::InvalidRequest(
                "Image exceeds 16 MiB preview limit.".into(),
            ));
        }
        if Path::new(&resource.relative_path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
        {
            validate_safe_svg_bytes(&bytes)?;
        }
        Ok(bytes)
    }

    pub fn open_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        self.open_editor_document_with_stat(project_id, resource)
            .map(|(doc, _)| doc)
    }

    pub fn open_editor_document_with_stat(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<(EditorDocument, Option<DiskFileStat>)> {
        let store = DbEditorStore(self.database());
        if resource.is_untitled() {
            return open_untitled(&store, project_id, resource).map(|doc| (doc, None));
        }
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let (doc, stat) = open_document_with_stat(&store, &workspace, resource)?;
        if !doc.dirty
            && doc.conflict.is_none()
            && let Some(stat) = stat
        {
            self.inner.editor_open_cache.record_clean(
                self.repo_state(),
                CleanStatRecord {
                    project_id,
                    resource: &doc.resource,
                    workspace_root: workspace.root(),
                    stat,
                    version: doc.disk.clone(),
                    line_ending: doc.line_ending.clone(),
                    encoding: doc.encoding,
                },
            );
        }
        Ok((doc, stat))
    }

    pub fn read_editor_disk_baseline(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<DiskBaseline>> {
        if resource.is_untitled() {
            return Ok(None);
        }
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        read_disk_baseline(&workspace, resource)
    }

    pub fn stat_editor_file_on_disk(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<DiskFileStat>> {
        if resource.is_untitled() {
            return Ok(None);
        }
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        stat_disk_file(&workspace, resource)
    }

    pub fn editor_file_on_disk(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<DocumentVersion> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        version_on_disk(&workspace, resource)
    }

    pub fn save_editor_document(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
    ) -> AppResult<EditorSaveResult> {
        self.save_editor_document_direct_with_stat(project_id, request)
            .map(|(saved, _)| saved)
    }

    pub fn save_editor_text_as_typed(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
    ) -> AppResult<EditorSaveResult> {
        self.save_editor_text_as_typed_direct_with_stat(project_id, request)
            .map(|(saved, _)| saved)
    }

    pub fn save_editor_document_direct_with_stat(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
    ) -> AppResult<(EditorSaveResult, Option<DiskFileStat>)> {
        let outcome = self.save_editor_document_checked(project_id, request, false)?;
        Ok((outcome.result, outcome.stat))
    }

    pub fn save_editor_text_as_typed_direct_with_stat(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
    ) -> AppResult<(EditorSaveResult, Option<DiskFileStat>)> {
        let outcome = self.save_editor_document_checked(project_id, request, true)?;
        Ok((outcome.result, outcome.stat))
    }

    pub(super) fn save_format(&self, project_id: &str) -> AppResult<SaveFormatOptions> {
        let settings = self.settings().editor_settings_in(project_id)?;
        let is_on = |key| settings.get(key) == Some(&EditorValue::Bool(true));
        Ok(SaveFormatOptions {
            trim_trailing_whitespace: is_on("files.trimTrailingWhitespace"),
            insert_final_newline: is_on("files.insertFinalNewline"),
        })
    }

    pub fn rebase_and_save_editor_document(
        &self,
        project_id: &str,
        request: BufferRebaseRequest,
    ) -> AppResult<EditorSaveResult> {
        self.save_editor_document_direct_with_stat(
            project_id,
            BufferSnapshotRequest {
                resource: request.resource,
                base: request.expected_disk,
                line_ending: request.line_ending,
                encoding: request.encoding,
                content: request.content,
                revision: request.revision,
            },
        )
        .map(|(saved, _)| saved)
    }
}

pub fn validate_safe_svg_bytes(bytes: &[u8]) -> AppResult<()> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| AppError::InvalidRequest("SVG file is not valid UTF-8.".into()))?;
    let lower = text.to_ascii_lowercase();
    for forbidden in [
        "<!entity",
        "<!doctype",
        "<image",
        "<feimage",
        "<script",
        "<foreignobject",
    ] {
        if lower.contains(forbidden) {
            return Err(AppError::InvalidRequest(format!(
                "SVG preview blocked unsafe construct `{forbidden}`."
            )));
        }
    }
    let bytes_l = lower.as_bytes();
    let mut pos = 0usize;
    while let Some(idx) = lower[pos..].find("href") {
        let start = pos + idx + 4;
        let rest = lower[start..].trim_start();
        if let Some(after_eq) = rest.strip_prefix('=') {
            let val = after_eq.trim_start();
            let quoted = val
                .strip_prefix('"')
                .or_else(|| val.strip_prefix('\''))
                .unwrap_or(val)
                .trim_start();
            if !quoted.starts_with('#') {
                return Err(AppError::InvalidRequest(
                    "SVG preview blocked external `href` reference.".into(),
                ));
            }
        }
        pos = start.min(bytes_l.len());
    }
    let mut u = 0usize;
    while let Some(idx) = lower[u..].find("url(") {
        u += idx + 4;
        let rest = lower[u..]
            .trim_start()
            .trim_start_matches(['"', '\''])
            .trim_start();
        if !rest.starts_with('#') {
            return Err(AppError::InvalidRequest(
                "SVG blocked external url().".into(),
            ));
        }
    }
    Ok(())
}
