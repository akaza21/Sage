//! Thin delegating facade for workspace files, editor documents, search, replace, and unsaved state.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

use sage_core::error::AppResult;
use sage_domain::editor::{
    BufferRebaseRequest, BufferSnapshotRequest, DocumentVersion, EditorDocument, EditorSaveResult,
    TextFile,
};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::project::{DirectoryListing, ProjectSummary, WorkspaceEntry};
use sage_domain::resource::ResourceRef;
use sage_workspace::path_index::query::Outcome;
use sage_workspace::search::replace::{ReplaceSpec, ShownMatches};
use sage_workspace::search::{SearchControl, WorkspaceSearchMatch, WorkspaceSearchOptions};

use super::{BackendRuntime, FileQuery, ReplaceReport, ReplacedFile};

impl BackendRuntime {
    pub fn project_summary(&self, project_id: &str) -> AppResult<ProjectSummary> {
        self.inner.engine.project_summary(project_id)
    }

    pub fn add_project_root(&self, project_id: &str, folder: &Path) -> AppResult<ProjectSummary> {
        self.inner.engine.add_project_root(project_id, folder)
    }

    pub fn list_directory(
        &self,
        project_id: &str,
        root_id: &str,
        relative_path: &str,
    ) -> AppResult<DirectoryListing> {
        self.inner
            .engine
            .list_directory(project_id, root_id, relative_path)
    }

    pub fn read_text_file(&self, project_id: &str, resource: &ResourceRef) -> AppResult<TextFile> {
        self.inner.engine.read_text_file(project_id, resource)
    }

    pub fn project_root_path(&self, project_id: &str, root_id: &str) -> Option<PathBuf> {
        self.inner.engine.project_root_path(project_id, root_id)
    }

    pub fn missing_project_folder(&self, project_id: &str) -> Option<PathBuf> {
        self.inner.engine.missing_project_folder(project_id)
    }

    pub fn resolve_resource_path_checked(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        allow_root: bool,
    ) -> AppResult<(PathBuf, u64)> {
        self.inner
            .engine
            .resolve_resource_path_checked(project_id, resource, allow_root)
    }

    pub fn read_image_file(&self, project_id: &str, resource: &ResourceRef) -> AppResult<Vec<u8>> {
        self.inner.engine.read_image_file(project_id, resource)
    }

    pub fn open_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        self.inner.engine.open_editor_document(project_id, resource)
    }

    pub fn editor_file_on_disk(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<DocumentVersion> {
        self.inner.engine.editor_file_on_disk(project_id, resource)
    }

    pub fn save_editor_document(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
    ) -> AppResult<EditorSaveResult> {
        self.inner.engine.save_editor_document(project_id, request)
    }

    pub fn save_editor_text_as_typed(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
    ) -> AppResult<EditorSaveResult> {
        self.inner
            .engine
            .save_editor_text_as_typed(project_id, request)
    }

    pub fn rebase_and_save_editor_document(
        &self,
        project_id: &str,
        request: BufferRebaseRequest,
    ) -> AppResult<EditorSaveResult> {
        self.inner
            .engine
            .rebase_and_save_editor_document(project_id, request)
    }

    pub fn create_workspace_file(
        &self,
        project_id: &str,
        parent: &ResourceRef,
        name: &str,
    ) -> AppResult<ResourceRef> {
        self.inner
            .engine
            .create_workspace_file(project_id, parent, name)
    }

    pub fn create_workspace_folder(
        &self,
        project_id: &str,
        parent: &ResourceRef,
        name: &str,
    ) -> AppResult<ResourceRef> {
        self.inner
            .engine
            .create_workspace_folder(project_id, parent, name)
    }

    pub fn rename_workspace_entry(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        new_name: &str,
    ) -> AppResult<ResourceRef> {
        self.inner
            .engine
            .rename_workspace_entry(project_id, resource, new_name)
    }

    pub fn move_workspace_file(
        &self,
        project_id: &str,
        from: &ResourceRef,
        to_folder: &ResourceRef,
    ) -> AppResult<ResourceRef> {
        self.inner
            .engine
            .move_workspace_file(project_id, from, to_folder)
    }

    pub fn copy_workspace_file(
        &self,
        project_id: &str,
        from: &ResourceRef,
        to_folder: &ResourceRef,
    ) -> AppResult<ResourceRef> {
        self.inner
            .engine
            .copy_workspace_file(project_id, from, to_folder)
    }

    pub fn check_folder_can_be_trashed(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<()> {
        self.inner
            .engine
            .check_folder_can_be_trashed(project_id, resource)
    }

    pub fn git_resolve_conflict(
        &self,
        project_id: &str,
        file: &ResourceRef,
        action: GitFileMutationAction,
        confirmed: bool,
    ) -> AppResult<bool> {
        self.inner
            .engine
            .git_resolve_conflict(project_id, file, action, confirmed)
    }

    pub fn trash_workspace_resource(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        is_directory: bool,
    ) -> AppResult<()> {
        self.inner
            .engine
            .trash_workspace_resource(project_id, resource, is_directory)
    }

    pub fn replace_in_files(
        &self,
        project_id: &str,
        spec: &ReplaceSpec,
        files: Vec<(ShownMatches, String)>,
    ) -> AppResult<ReplaceReport> {
        self.inner.engine.replace_in_files(project_id, spec, files)
    }

    pub fn undo_replace(
        &self,
        project_id: &str,
        files: Vec<ReplacedFile>,
    ) -> Vec<(ReplacedFile, String)> {
        self.inner.engine.undo_replace(project_id, files)
    }

    pub fn file_in_project(&self, project_id: &str, path: &Path) -> AppResult<ResourceRef> {
        self.inner.engine.file_in_project(project_id, path)
    }

    pub fn save_editor_text_as(
        &self,
        project_id: &str,
        request: BufferRebaseRequest,
    ) -> AppResult<EditorSaveResult> {
        self.inner.engine.save_editor_text_as(project_id, request)
    }

    pub fn search_workspace(
        &self,
        project_id: &str,
        query: &str,
        options: &WorkspaceSearchOptions,
        control: &SearchControl,
    ) -> AppResult<(Vec<WorkspaceSearchMatch>, bool)> {
        self.inner
            .engine
            .search_workspace(project_id, query, options, control)
    }

    pub fn list_workspace_files_bounded(
        &self,
        project_id: &str,
    ) -> AppResult<Option<(Vec<WorkspaceEntry>, bool)>> {
        self.inner.engine.list_workspace_files_bounded(project_id)
    }

    pub fn find_files(&self, project_id: &str, query: &FileQuery) -> AppResult<Outcome> {
        self.inner.engine.find_files(project_id, query)
    }

    pub fn keep_unsaved_text(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
        latest_revision: &AtomicU64,
    ) -> AppResult<()> {
        self.inner
            .engine
            .keep_unsaved_text(project_id, request, latest_revision)
    }

    pub fn forget_unsaved_text(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        revision: u64,
        latest_revision: &AtomicU64,
    ) -> AppResult<()> {
        self.inner
            .engine
            .forget_unsaved_text(project_id, resource, revision, latest_revision)
    }

    pub fn quit_without_saving(&self, files: &[(String, ResourceRef)]) {
        self.inner.engine.quit_without_saving(files);
    }

    pub fn finish_interrupted_saves(&self) {
        self.inner.engine.finish_interrupted_saves();
    }

    pub fn discard_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        self.inner
            .engine
            .discard_editor_document(project_id, resource)
    }

    pub fn discard_unsaved_text(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        self.inner.engine.discard_unsaved_text(project_id, resource)
    }
}
