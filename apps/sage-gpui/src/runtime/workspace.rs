//! Thin host-routed facade for workspace files, editor documents, search, replace, and unsaved state.

use std::path::{Path, PathBuf};

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{
    BufferRebaseRequest, BufferSnapshotRequest, DocumentVersion, EditorDocument, EditorSaveResult,
    TextFile,
};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::project::{DirectoryListing, ProjectSummary};
use sage_domain::resource::ResourceRef;
use sage_editor::{DiskBaseline, DiskFileStat};
use sage_host_protocol::id::{HostId, RemotePath};
use sage_host_protocol::rpc::{GitOpRequest, WorkspaceEntryCreateKind, WorkspaceOpRequest};
use sage_host_runtime::DirListOutcome;
use sage_repo_state::RefreshReason;

use super::BackendRuntime;
use super::remote_answers::remote_unsupported;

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
        self.list_directory_with_refresh(project_id, root_id, relative_path, false)
    }

    pub fn list_directories(
        &self,
        project_id: &str,
        dirs: &[(String, String)],
    ) -> Vec<((String, String), DirListOutcome)> {
        self.list_directories_with_refresh(project_id, dirs, false)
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
        self.open_editor_document_with_stat(project_id, resource)
            .map(|(doc, _)| doc)
    }

    pub fn open_editor_document_with_stat(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<(EditorDocument, Option<DiskFileStat>)> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .open_editor_document_with_stat(project_id, resource),
            host => self
                .remote_open_editor_document(host, project_id, resource)
                .map(|doc| (doc, None)),
        }
    }

    pub fn read_editor_disk_baseline(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<DiskBaseline>> {
        if self.host_for_project(project_id).is_remote() {
            return Ok(None);
        }
        self.inner
            .engine
            .read_editor_disk_baseline(project_id, resource)
    }

    pub fn stat_editor_file_on_disk(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Option<DiskFileStat>> {
        if self.host_for_project(project_id).is_remote() {
            return Ok(None);
        }
        self.inner
            .engine
            .stat_editor_file_on_disk(project_id, resource)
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
        let resource = request.resource.clone();
        match self.host_for_project(project_id) {
            HostId::Local => {
                let res = self
                    .inner
                    .engine
                    .save_editor_document_direct_with_stat(project_id, request)?;
                self.shared_diff_cache()
                    .invalidate_resource(HostId::Local, project_id, &resource);
                Ok(res)
            }
            host => self
                .remote_save_editor_document(host, project_id, request, false)
                .map(|saved| (saved, None)),
        }
    }

    pub fn save_editor_text_as_typed_direct_with_stat(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
    ) -> AppResult<(EditorSaveResult, Option<DiskFileStat>)> {
        let resource = request.resource.clone();
        match self.host_for_project(project_id) {
            HostId::Local => {
                let res = self
                    .inner
                    .engine
                    .save_editor_text_as_typed_direct_with_stat(project_id, request)?;
                self.shared_diff_cache()
                    .invalidate_resource(HostId::Local, project_id, &resource);
                Ok(res)
            }
            host => self
                .remote_save_editor_document(host, project_id, request, true)
                .map(|saved| (saved, None)),
        }
    }

    pub fn rebase_and_save_editor_document(
        &self,
        project_id: &str,
        request: BufferRebaseRequest,
    ) -> AppResult<EditorSaveResult> {
        let resource = request.resource.clone();
        let host = self.host_for_project(project_id);
        let res = match host {
            HostId::Local => self
                .inner
                .engine
                .rebase_and_save_editor_document(project_id, request),
            remote => self.remote_rebase_editor_document(remote, project_id, request),
        };
        if res.is_ok() {
            self.shared_diff_cache()
                .invalidate_resource(host, project_id, &resource);
        }
        res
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
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_workspace_value(
                host,
                WorkspaceOpRequest::MoveFile {
                    project_id: project_id.to_owned(),
                    from: from.clone(),
                    to_folder: to_folder.clone(),
                },
            );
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
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_workspace_value(
                host,
                WorkspaceOpRequest::CopyFile {
                    project_id: project_id.to_owned(),
                    from: from.clone(),
                    to_folder: to_folder.clone(),
                },
            );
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
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let answer = self.remote_git_value(
                host,
                GitOpRequest::ResolveConflict {
                    project_id: project_id.to_owned(),
                    resource: file.clone(),
                    action,
                    confirmed,
                },
            );
            self.refresh_repo_state(host, project_id, RefreshReason::GitMutation);
            return answer;
        }
        self.inner
            .engine
            .git_resolve_conflict(project_id, file, action, confirmed)
    }

    pub(crate) fn is_resource_gone(&self, project_id: &str, resource: &ResourceRef) -> bool {
        self.host_for_project(project_id).is_remote()
            || self.inner.engine.is_resource_gone(project_id, resource)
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
}
