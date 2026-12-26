//! Thin host-routed facade for workspace files, editor documents, search, replace, and unsaved state.

use std::path::{Path, PathBuf};

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{
    BufferRebaseRequest, BufferSnapshotRequest, DocumentVersion, EditorDocument, EditorSaveResult,
    TextFile,
};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::project::{DirectoryListing, ProjectSummary, WorkspaceEntry};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{HostId, RemotePath};
use sage_host_protocol::rpc::WorkspaceEntryCreateKind;
use sage_workspace::path_index::query::Outcome;
use sage_workspace::search::replace::{ReplaceSpec, ShownMatches};
use sage_workspace::search::{SearchControl, WorkspaceSearchMatch, WorkspaceSearchOptions};

use super::host_router_workspace::remote_unsupported;
use super::{BackendRuntime, FileQuery, ReplaceReport, ReplacedFile};

impl BackendRuntime {
    pub fn project_summary(&self, project_id: &str) -> AppResult<ProjectSummary> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let snap = self.switch_project_for_host(host, project_id)?;
            return snap
                .project
                .ok_or_else(|| AppError::InvalidRequest("remote project not found".into()));
        }
        self.inner.engine.project_summary(project_id)
    }

    pub fn add_project_root(&self, project_id: &str, folder: &Path) -> AppResult<ProjectSummary> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let remote = RemotePath::new(folder.to_string_lossy().into_owned())
                .map_err(|e| AppError::InvalidRequest(e.to_string()))?;
            return self.add_project_root_for_host(host, project_id, remote);
        }
        self.inner.engine.add_project_root(project_id, folder)
    }

    pub fn list_directory(
        &self,
        project_id: &str,
        root_id: &str,
        relative_path: &str,
    ) -> AppResult<DirectoryListing> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .list_directory(project_id, root_id, relative_path),
            host => self.remote_list_directory(host, project_id, root_id, relative_path),
        }
    }

    pub fn read_text_file(&self, project_id: &str, resource: &ResourceRef) -> AppResult<TextFile> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.read_text_file(project_id, resource),
            host => self.remote_read_text_file(host, project_id, resource),
        }
    }

    pub fn project_root_path(&self, project_id: &str, root_id: &str) -> Option<PathBuf> {
        if self.host_for_project(project_id).is_remote() {
            return None;
        }
        self.inner.engine.project_root_path(project_id, root_id)
    }

    pub fn missing_project_folder(&self, project_id: &str) -> Option<PathBuf> {
        if self.host_for_project(project_id).is_remote() {
            return None;
        }
        self.inner.engine.missing_project_folder(project_id)
    }

    pub fn resolve_resource_path_checked(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        allow_root: bool,
    ) -> AppResult<(PathBuf, u64)> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Opening local filesystem paths"));
        }
        self.inner
            .engine
            .resolve_resource_path_checked(project_id, resource, allow_root)
    }

    pub fn read_image_file(&self, project_id: &str, resource: &ResourceRef) -> AppResult<Vec<u8>> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.read_image_file(project_id, resource),
            host => self.remote_read_image_file(host, project_id, resource),
        }
    }

    pub fn open_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.open_editor_document(project_id, resource),
            host => self.remote_open_editor_document(host, project_id, resource),
        }
    }

    pub fn editor_file_on_disk(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<DocumentVersion> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.editor_file_on_disk(project_id, resource),
            host => self.remote_editor_file_on_disk(host, project_id, resource),
        }
    }

    pub fn save_editor_document(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
    ) -> AppResult<EditorSaveResult> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.save_editor_document(project_id, request),
            host => self.remote_save_editor_document(host, project_id, request, false),
        }
    }

    pub fn save_editor_text_as_typed(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
    ) -> AppResult<EditorSaveResult> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .save_editor_text_as_typed(project_id, request),
            host => self.remote_save_editor_document(host, project_id, request, true),
        }
    }

    pub fn rebase_and_save_editor_document(
        &self,
        project_id: &str,
        request: BufferRebaseRequest,
    ) -> AppResult<EditorSaveResult> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .rebase_and_save_editor_document(project_id, request),
            host => self.remote_rebase_editor_document(host, project_id, request),
        }
    }

    pub fn create_workspace_file(
        &self,
        project_id: &str,
        parent: &ResourceRef,
        name: &str,
    ) -> AppResult<ResourceRef> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .create_workspace_file(project_id, parent, name),
            host => self.remote_create_workspace_entry(
                host,
                project_id,
                parent,
                name,
                WorkspaceEntryCreateKind::File,
            ),
        }
    }

    pub fn create_workspace_folder(
        &self,
        project_id: &str,
        parent: &ResourceRef,
        name: &str,
    ) -> AppResult<ResourceRef> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .create_workspace_folder(project_id, parent, name),
            host => self.remote_create_workspace_entry(
                host,
                project_id,
                parent,
                name,
                WorkspaceEntryCreateKind::Directory,
            ),
        }
    }

    pub fn rename_workspace_entry(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        new_name: &str,
    ) -> AppResult<ResourceRef> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .rename_workspace_entry(project_id, resource, new_name),
            host => self.remote_rename_workspace_entry(host, project_id, resource, new_name),
        }
    }

    pub fn move_workspace_file(
        &self,
        project_id: &str,
        from: &ResourceRef,
        to_folder: &ResourceRef,
    ) -> AppResult<ResourceRef> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Moving files across folders"));
        }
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
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Copying files"));
        }
        self.inner
            .engine
            .copy_workspace_file(project_id, from, to_folder)
    }

    pub fn check_folder_can_be_trashed(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<()> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .check_folder_can_be_trashed(project_id, resource),
            host => self.remote_check_folder_can_be_trashed(host, project_id, resource),
        }
    }

    pub fn git_resolve_conflict(
        &self,
        project_id: &str,
        file: &ResourceRef,
        action: GitFileMutationAction,
        confirmed: bool,
    ) -> AppResult<bool> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Resolving merge conflicts"));
        }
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
        match self.host_for_project(project_id) {
            HostId::Local => {
                self.inner
                    .engine
                    .trash_workspace_resource(project_id, resource, is_directory)
            }
            host => self.remote_trash_workspace_resource(host, project_id, resource, is_directory),
        }
    }

    pub fn replace_in_files(
        &self,
        project_id: &str,
        spec: &ReplaceSpec,
        files: Vec<(ShownMatches, String)>,
    ) -> AppResult<ReplaceReport> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Search and replace across files"));
        }
        self.inner.engine.replace_in_files(project_id, spec, files)
    }

    pub fn undo_replace(
        &self,
        project_id: &str,
        files: Vec<ReplacedFile>,
    ) -> Vec<(ReplacedFile, String)> {
        if self.host_for_project(project_id).is_remote() {
            return files
                .into_iter()
                .map(|f| {
                    (
                        f,
                        "Undoing replace is not available for remote projects yet.".into(),
                    )
                })
                .collect();
        }
        self.inner.engine.undo_replace(project_id, files)
    }

    pub fn file_in_project(&self, project_id: &str, path: &Path) -> AppResult<ResourceRef> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Resolving local paths"));
        }
        self.inner.engine.file_in_project(project_id, path)
    }

    pub fn save_editor_text_as(
        &self,
        project_id: &str,
        request: BufferRebaseRequest,
    ) -> AppResult<EditorSaveResult> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.save_editor_text_as(project_id, request),
            host => self.remote_save_editor_text_as(host, project_id, request),
        }
    }

    pub fn search_workspace(
        &self,
        project_id: &str,
        query: &str,
        options: &WorkspaceSearchOptions,
        control: &SearchControl,
    ) -> AppResult<(Vec<WorkspaceSearchMatch>, bool)> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .search_workspace(project_id, query, options, control),
            host => self.remote_search_workspace(host, project_id, query, options),
        }
    }

    pub fn list_workspace_files_bounded(
        &self,
        project_id: &str,
    ) -> AppResult<Option<(Vec<WorkspaceEntry>, bool)>> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.list_workspace_files_bounded(project_id),
            host => self.remote_list_workspace_files_bounded(host, project_id),
        }
    }

    pub fn find_files(&self, project_id: &str, query: &FileQuery) -> AppResult<Outcome> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.find_files(project_id, query),
            host => self.remote_find_files(host, project_id, query),
        }
    }
}
