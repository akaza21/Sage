//! Bounded workspace listing/search/quick-open and `sage-editor` atomic persistence seam.

use std::ops::ControlFlow;
use std::path::Path;

use sage_core::error::{AppError, AppResult};
use sage_db::database::Database;
use sage_domain::editor::{
    BufferSnapshotAck, BufferSnapshotRequest, DocumentVersion, EditorDocument, EditorSaveResult,
    PersistedEditorBuffer, ReplaceRecord, TextFile,
};
use sage_domain::project::{DirectoryListing, WorkspaceEntry};
use sage_domain::resource::ResourceRef;
use sage_editor::{
    EditorPersistence, SaveFormatOptions, discard_document, open_document,
    save_document_with_options, snapshot_buffer,
};
use sage_workbench_store::{EditorBufferStore, ReplaceRecordStore};

use super::BackendRuntime;

/// Hard UI list caps from `AGENTS.md`.
pub const MAX_EXPLORER_ENTRIES: usize = 500;
pub const MAX_SEARCH_MATCHES: usize = 500;
pub const MAX_GIT_CHANGES: usize = 300;
const MAX_QUICK_OPEN_FILES: usize = 5_000;
const MAX_WALK_FILES: usize = 200_000;

/// Single workspace search match (bounded by `MAX_SEARCH_MATCHES`).
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub resource: ResourceRef,
    pub line_number: usize,
    pub preview: String,
}

/// Zero-overhead adapter implementing `sage_editor::EditorPersistence` over `Database`.
struct DbEditorStore<'a>(&'a Database);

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

impl BackendRuntime {
    pub fn list_directory(
        &self,
        project_id: &str,
        root_id: &str,
        relative_path: &str,
    ) -> AppResult<DirectoryListing> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let is_root = relative_path.is_empty();
        let mut listing = workspace.list_directory(&ResourceRef {
            root_id: root_id.to_owned(),
            relative_path: relative_path.to_owned(),
        })?;
        listing.entries.retain(|entry| {
            !matches!(entry.name.as_str(), ".git" | "node_modules")
                && !(is_root && entry.name == "target")
        });
        if listing.entries.len() > MAX_EXPLORER_ENTRIES {
            listing.entries.truncate(MAX_EXPLORER_ENTRIES);
            listing.truncated = true;
        }
        Ok(listing)
    }

    pub fn read_text_file(&self, project_id: &str, resource: &ResourceRef) -> AppResult<TextFile> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        workspace.read_text_file(resource)
    }

    /// Reads an image file from a verified workspace root with a strict 16 MiB cap.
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

    /// Opens a document through `sage-editor`, recording its disk base fingerprint for conflict checks.
    pub fn open_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let store = DbEditorStore(&self.inner.database);
        open_document(&store, &workspace, resource)
    }

    /// Snapshots and saves atomically using the caller's original `base` fingerprint & `revision`.
    pub fn save_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        base: DocumentVersion,
        line_ending: String,
        revision: u64,
        content: String,
    ) -> AppResult<EditorSaveResult> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let store = DbEditorStore(&self.inner.database);
        let request = BufferSnapshotRequest {
            resource: resource.clone(),
            base: base.clone(),
            line_ending,
            content,
            revision,
        };
        if let Err(err) = snapshot_buffer(&store, &workspace, request) {
            if let Ok(fresh) = open_document(&store, &workspace, resource)
                && fresh.base.fingerprint != base.fingerprint
            {
                return Ok(EditorSaveResult {
                    outcome: "conflict".into(),
                    document: fresh,
                });
            }
            return Err(err);
        }
        save_document_with_options(&store, &workspace, resource, SaveFormatOptions::default())
    }

    /// Discards any persisted editor buffer so the tab can reload cleanly from disk after a conflict.
    pub fn discard_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let store = DbEditorStore(&self.inner.database);
        discard_document(&store, &workspace, resource)
    }

    /// Bounded workspace text search (skips `.git`, `node_modules`, root `target`; caps at 500 matches / 200k files).
    pub fn search_workspace(&self, project_id: &str, query: &str) -> AppResult<Vec<SearchHit>> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let workspace = self.primary_workspace(project_id)?;
        let root_id = workspace.root_id().to_owned();
        let mut hits = Vec::new();
        let mut scanned = 0usize;
        let _ = walk_files_bounded(workspace.root(), "", &mut scanned, &mut |rel, full| {
            if hits.len() >= MAX_SEARCH_MATCHES {
                return ControlFlow::Break(true);
            }
            if let Ok(meta) = std::fs::metadata(full)
                && meta.len() > 2 * 1024 * 1024
            {
                return ControlFlow::Continue(());
            }
            if let Ok(content) = std::fs::read_to_string(full) {
                for (idx, line) in content.lines().enumerate() {
                    if line.to_lowercase().contains(&needle) {
                        hits.push(SearchHit {
                            resource: ResourceRef {
                                root_id: root_id.clone(),
                                relative_path: rel.to_owned(),
                            },
                            line_number: idx + 1,
                            preview: line.trim().chars().take(160).collect(),
                        });
                        if hits.len() >= MAX_SEARCH_MATCHES {
                            return ControlFlow::Break(true);
                        }
                    }
                }
            }
            ControlFlow::Continue(())
        });
        Ok(hits)
    }

    /// Walks workspace files once (intended for background threads) with explicit fail-closed truncation.
    pub fn list_workspace_files_bounded(
        &self,
        project_id: &str,
    ) -> AppResult<(Vec<WorkspaceEntry>, bool)> {
        let workspace = self.primary_workspace(project_id)?;
        let root_id = workspace.root_id().to_owned();
        let mut entries = Vec::new();
        let mut scanned = 0usize;
        let truncated =
            match walk_files_bounded(workspace.root(), "", &mut scanned, &mut |rel, _| {
                if entries.len() >= MAX_QUICK_OPEN_FILES {
                    return ControlFlow::Break(true);
                }
                let name = rel.rsplit('/').next().unwrap_or(rel).to_owned();
                entries.push(WorkspaceEntry {
                    name,
                    resource: ResourceRef {
                        root_id: root_id.clone(),
                        relative_path: rel.to_owned(),
                    },
                    kind: "file".into(),
                    byte_len: None,
                    ignored: false,
                });
                ControlFlow::Continue(())
            }) {
                ControlFlow::Break(trunc) => trunc,
                ControlFlow::Continue(trunc) => trunc,
            };
        Ok((entries, truncated))
    }
}

/// Bounded walk that stops immediately across parent folders on `ControlFlow::Break`,
/// counts both dirs and files toward `MAX_WALK_FILES`, and fails closed on `read_dir` errors.
fn walk_files_bounded(
    dir: &Path,
    prefix: &str,
    scanned: &mut usize,
    visit: &mut impl FnMut(&str, &Path) -> ControlFlow<bool>,
) -> ControlFlow<bool, bool> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return ControlFlow::Continue(true);
    };
    let mut truncated = false;
    for entry in entries {
        let Ok(entry) = entry else {
            return ControlFlow::Continue(true);
        };
        if *scanned >= MAX_WALK_FILES {
            return ControlFlow::Break(true);
        }
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if matches!(name_str, ".git" | "node_modules")
            || (prefix.is_empty() && name_str == "target")
        {
            continue;
        }
        let full = entry.path();
        let rel = if prefix.is_empty() {
            name_str.to_owned()
        } else {
            format!("{prefix}/{name_str}")
        };
        let Ok(ft) = entry.file_type() else {
            truncated = true;
            continue;
        };
        *scanned += 1;
        if ft.is_dir() {
            match walk_files_bounded(&full, &rel, scanned, visit) {
                ControlFlow::Break(t) => return ControlFlow::Break(t || truncated),
                ControlFlow::Continue(t) => truncated |= t,
            }
        } else if ft.is_file()
            && let ControlFlow::Break(t) = visit(&rel, &full)
        {
            return ControlFlow::Break(t || truncated);
        }
    }
    ControlFlow::Continue(truncated)
}

/// Rejects SVGs that could trigger external file/SMB reads or XXE in `usvg`'s default resolver.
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
    Ok(())
}
