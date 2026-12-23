//! Bounded multi-root workspace listing/search/quick-open, Explorer CRUD, and `sage-editor` persistence seam.

mod replace;
mod search;

pub use self::search::{FileQuery, next_file_search};

use std::path::Path;
use std::sync::{Arc, atomic::AtomicBool};

use sage_core::error::{AppError, AppResult};
use sage_db::database::Database;
use sage_domain::editor::{
    BufferRebaseRequest, BufferSnapshotAck, BufferSnapshotRequest, DocumentVersion, EditorDocument,
    EditorSaveResult, PersistedEditorBuffer, ReplaceRecord, TextFile,
};
use sage_domain::file_operations::TrashResourceKind;
use sage_domain::project::{DirectoryListing, ProjectSummary};
use sage_domain::resource::ResourceRef;
use sage_editor::{
    EditorPersistence, SaveFormatOptions, discard_document, open_document, rebase_buffer,
    save_document_with_options, snapshot_buffer,
};
use sage_workbench_store::{EditorBufferStore, ProjectRegistryStore, ReplaceRecordStore};
use sage_workspace::file_rename::FileRenameMarker;
use sage_workspace::resource_trash::ResourceTrashMarker;

use super::BackendRuntime;

/// Hard UI list caps from `AGENTS.md`.
pub const MAX_EXPLORER_ENTRIES: usize = 500;
pub const MAX_SEARCH_MATCHES: usize = sage_workspace::search::types::MAX_SEARCH_RESULTS;
pub const MAX_GIT_CHANGES: usize = sage_git::MAX_STATUS_CHANGES;

/// Single workspace search match (bounded by `MAX_SEARCH_MATCHES`).
pub use sage_workspace::search::WorkspaceSearchMatch as SearchHit;

pub use replace::{ReplaceReport, ReplacedFile};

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
    pub fn add_project_root(&self, project_id: &str, folder: &Path) -> AppResult<ProjectSummary> {
        self.inner.database.add_project_root(project_id, folder)
    }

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

    pub fn create_workspace_file(
        &self,
        project_id: &str,
        parent: &ResourceRef,
        basename: &str,
    ) -> AppResult<ResourceRef> {
        let workspace = self.workspace_for_root(project_id, &parent.root_id)?;
        let committed = Arc::new(AtomicBool::new(false));
        let commit = workspace.create_empty_file_observed(parent, basename, committed);
        self.after_workspace_edit(project_id, commit.map(|commit| commit.resource))
    }

    pub fn create_workspace_folder(
        &self,
        project_id: &str,
        parent: &ResourceRef,
        basename: &str,
    ) -> AppResult<ResourceRef> {
        let workspace = self.workspace_for_root(project_id, &parent.root_id)?;
        let committed = Arc::new(AtomicBool::new(false));
        let commit = workspace.create_directory_observed(parent, basename, committed);
        self.after_workspace_edit(project_id, commit.map(|commit| commit.resource))
    }

    pub fn rename_workspace_file(
        &self,
        project_id: &str,
        source: &ResourceRef,
        basename: &str,
    ) -> AppResult<ResourceRef> {
        let workspace = self.workspace_for_root(project_id, &source.root_id)?;
        let marker = Arc::new(FileRenameMarker::default());
        let commit = workspace.rename_file_observed(source, basename, marker);
        self.after_workspace_edit(project_id, commit.map(|commit| commit.target))
    }

    pub fn move_workspace_file(
        &self,
        project_id: &str,
        source: &ResourceRef,
        folder: &ResourceRef,
    ) -> AppResult<ResourceRef> {
        let workspace = self.workspace_for_root(project_id, &source.root_id)?;
        self.after_workspace_edit(project_id, workspace.move_file(source, folder))
    }

    pub fn check_folder_can_be_trashed(
        &self,
        project_id: &str,
        folder: &ResourceRef,
    ) -> AppResult<()> {
        self.workspace_for_root(project_id, &folder.root_id)?
            .resource_trash_identity(folder, TrashResourceKind::EmptyFolder)
            .map(drop)
    }

    pub fn trash_workspace_resource(
        &self,
        project_id: &str,
        source: &ResourceRef,
        is_dir: bool,
    ) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, &source.root_id)?;
        let kind = if is_dir {
            TrashResourceKind::EmptyFolder
        } else {
            TrashResourceKind::File
        };
        let identity = workspace.resource_trash_identity(source, kind)?;
        let marker = Arc::new(ResourceTrashMarker::default());
        let trashed = workspace.trash_resource_observed(source, kind, identity, marker);
        self.after_workspace_edit(project_id, trashed.map(|_| ()))
    }

    pub fn read_text_file(&self, project_id: &str, resource: &ResourceRef) -> AppResult<TextFile> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        workspace.read_text_file(resource)
    }

    /// Returns the filesystem path of a verified project root.
    pub fn project_root_path(&self, project_id: &str, root_id: &str) -> Option<std::path::PathBuf> {
        let roots = self.inner.database.root_records(project_id).ok()?;
        roots
            .into_iter()
            .find(|r| r.id == root_id)
            .map(|r| r.absolute_path)
    }

    /// Resolves a verified local file or folder path (including the project root itself when
    /// `allow_root` is `true`, e.g. for `Reveal in folder` — `P3-12`).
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

    pub fn open_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let store = DbEditorStore(&self.inner.database);
        open_document(&store, &workspace, resource)
    }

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
        let saved =
            save_document_with_options(&store, &workspace, resource, SaveFormatOptions::default());
        self.after_workspace_edit(project_id, saved)
    }

    /// Rebases an unsaved editor buffer onto `expected_disk` and atomically overwrites disk.
    pub fn rebase_and_save_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        expected_disk: DocumentVersion,
        line_ending: String,
        revision: u64,
        content: String,
    ) -> AppResult<EditorSaveResult> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let store = DbEditorStore(&self.inner.database);
        let rebased = rebase_buffer(
            &store,
            &workspace,
            BufferRebaseRequest {
                resource: resource.clone(),
                expected_disk,
                line_ending,
                content,
                revision,
            },
        )?;
        if rebased.outcome != "rebased" {
            return Ok(rebased);
        }
        let saved =
            save_document_with_options(&store, &workspace, resource, SaveFormatOptions::default());
        self.after_workspace_edit(project_id, saved)
    }

    pub fn discard_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        let workspace = self.workspace_for_root(project_id, &resource.root_id)?;
        let store = DbEditorStore(&self.inner.database);
        discard_document(&store, &workspace, resource)
    }

    pub fn discard_unsaved_text(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        if self
            .workspace_for_root(project_id, &resource.root_id)
            .is_ok()
        {
            self.discard_editor_document(project_id, resource).map(drop)
        } else {
            self.inner
                .database
                .delete_editor_buffer(project_id, resource)
        }
    }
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
