//! Remote project ownership registry and `WorkspaceOpRequest` routing for `BackendRuntime`.

use std::collections::HashSet;
use std::io::ErrorKind;

use sage_acp_store::ListedThread;
use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{
    BufferRebaseRequest, BufferSnapshotRequest, DocumentVersion, EditorDocument, EditorSaveResult,
    TextFile,
};
use sage_domain::project::{BootstrapSnapshot, DirectoryListing, ProjectSummary};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{HostId, HostInstanceId, RemotePath};
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, WorkspaceEntryCreateKind, WorkspaceOpRequest, WorkspaceOpResponse,
};
use sage_repo_state::RefreshReason;
use serde::de::DeserializeOwned;

use super::BackendRuntime;
use super::remote_answers::unreadable;
use super::remote_hosts::transport::lock;

fn validate_entry_name(name: &str) -> AppResult<&str> {
    if name.contains(['/', '\\']) || name.is_empty() || name == "." || name == ".." {
        return Err(AppError::InvalidRequest(
            "Choose a single file or folder name without slashes.".into(),
        ));
    }
    Ok(name)
}

fn join_rel(parent: &str, name: &str) -> AppResult<String> {
    let valid = validate_entry_name(name)?;
    if parent.is_empty() {
        Ok(valid.to_owned())
    } else {
        Ok(format!("{}/{valid}", parent.trim_end_matches('/')))
    }
}

fn sibling_rel(current: &str, new_name: &str) -> AppResult<String> {
    let valid = validate_entry_name(new_name)?;
    Ok(match current.rsplit_once('/') {
        Some((dir, _)) if !dir.is_empty() => format!("{dir}/{valid}"),
        _ => valid.to_owned(),
    })
}

impl BackendRuntime {
    pub fn register_remote_projects(&self, iid: HostInstanceId, snap: &BootstrapSnapshot) {
        let mut map = lock(&self.inner.remote_hosts.project_hosts);
        if let Some(p) = &snap.project {
            map.insert(p.id.clone(), iid);
        }
        for p in &snap.projects {
            map.insert(p.id.clone(), iid);
        }
        for p in &snap.unscoped_chats {
            map.insert(p.id.clone(), iid);
        }
    }

    pub fn register_remote_project(&self, iid: HostInstanceId, project_id: &str) {
        lock(&self.inner.remote_hosts.project_hosts).insert(project_id.to_owned(), iid);
    }

    pub(crate) fn kept_remote_threads(&self, iid: HostInstanceId) -> Vec<ListedThread> {
        let kept = self.settings().remote_host_threads(&iid.to_string());
        let kept = kept.unwrap_or_else(|error| {
            tracing::warn!(%error, "the kept threads of a remote computer were not read");
            Vec::new()
        });
        self.claim_kept_projects(iid, &kept);
        kept
    }

    fn claim_kept_projects(&self, iid: HostInstanceId, threads: &[ListedThread]) {
        let projects: HashSet<&str> = threads.iter().map(|t| t.project_id.as_str()).collect();
        for project_id in projects {
            if self.inner.engine.project_summary(project_id).is_err() {
                let mut owners = lock(&self.inner.remote_hosts.project_hosts);
                owners.entry(project_id.to_owned()).or_insert(iid);
            }
        }
    }

    pub(super) fn release_shared_projects(&self, iid: HostInstanceId) {
        let is_here = |id: &String| self.inner.engine.project_summary(id).is_ok();
        lock(&self.inner.remote_hosts.project_hosts)
            .retain(|project_id, owner| *owner != iid || !is_here(project_id));
    }

    pub fn host_for_project(&self, project_id: &str) -> HostId {
        lock(&self.inner.remote_hosts.project_hosts)
            .get(project_id)
            .copied()
            .map_or(HostId::Local, HostId::Remote)
    }

    pub async fn add_project_root_on_host(
        &self,
        host_id: HostId,
        project_id: &str,
        folder: RemotePath,
    ) -> AppResult<ProjectSummary> {
        match host_id {
            HostId::Local => self
                .inner
                .engine
                .add_project_root(project_id, std::path::Path::new(folder.as_str())),
            HostId::Remote(iid) => match self
                .call_host(
                    host_id,
                    HostRequest::AddProjectRoot {
                        project_id: project_id.to_owned(),
                        folder,
                    },
                )
                .await?
            {
                HostResponse::ProjectSummary(summary) => {
                    self.register_remote_project(iid, &summary.id);
                    Ok(summary)
                }
                _ => Err(AppError::InvalidRequest(
                    "unexpected AddProjectRoot response".into(),
                )),
            },
        }
    }

    pub(super) fn remote_workspace_op(
        &self,
        host_id: HostId,
        op: WorkspaceOpRequest,
    ) -> AppResult<WorkspaceOpResponse> {
        match self.call_host_blocking(host_id, HostRequest::WorkspaceOp(op))? {
            HostResponse::WorkspaceOp(resp) => Ok(resp),
            _ => Err(AppError::InvalidRequest(
                "unexpected WorkspaceOp response".into(),
            )),
        }
    }

    pub(super) fn remote_list_directory(
        &self,
        host_id: HostId,
        project_id: &str,
        root_id: &str,
        relative_path: &str,
    ) -> AppResult<DirectoryListing> {
        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::Browse {
                project_id: project_id.to_owned(),
                root_id: root_id.to_owned(),
                relative_path: relative_path.to_owned(),
            },
        )? {
            WorkspaceOpResponse::Browse(listing) => Ok(listing),
            _ => Err(AppError::InvalidRequest(
                "unexpected Browse response".into(),
            )),
        }
    }

    pub(super) fn remote_read_text_file(
        &self,
        host_id: HostId,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<TextFile> {
        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::ReadText {
                project_id: project_id.to_owned(),
                resource: resource.clone(),
            },
        )? {
            WorkspaceOpResponse::ReadText(file) => Ok(file),
            _ => Err(AppError::InvalidRequest(
                "unexpected ReadText response".into(),
            )),
        }
    }

    pub(super) fn remote_read_image_file(
        &self,
        host_id: HostId,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<Vec<u8>> {
        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::ReadImage {
                project_id: project_id.to_owned(),
                resource: resource.clone(),
            },
        )? {
            WorkspaceOpResponse::ReadImage { bytes } => Ok(bytes),
            _ => Err(AppError::InvalidRequest(
                "unexpected ReadImage response".into(),
            )),
        }
    }

    pub(super) fn remote_open_editor_document(
        &self,
        host_id: HostId,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        match self.remote_open_editor_if_changed(host_id, project_id, resource, None)? {
            super::EditorConditionalOpen::Changed { document, .. } => Ok(*document),
            super::EditorConditionalOpen::Deleted { .. } => Err(AppError::Io(std::io::Error::new(
                ErrorKind::NotFound,
                "file was deleted on disk",
            ))),
            super::EditorConditionalOpen::Unchanged { .. } => Err(AppError::InvalidRequest(
                "unexpected unchanged response for unconditional open".into(),
            )),
        }
    }

    pub(super) fn remote_editor_file_on_disk(
        &self,
        host_id: HostId,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<DocumentVersion> {
        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::EditorFileOnDisk {
                project_id: project_id.to_owned(),
                resource: resource.clone(),
            },
        )? {
            WorkspaceOpResponse::DocumentVersion(ver) => Ok(ver),
            _ => Err(AppError::InvalidRequest(
                "unexpected EditorFileOnDisk response".into(),
            )),
        }
    }

    pub(super) fn remote_save_editor_document(
        &self,
        host_id: HostId,
        project_id: &str,
        request: BufferSnapshotRequest,
        as_typed: bool,
    ) -> AppResult<EditorSaveResult> {
        let resource = request.resource.clone();
        let content_for_receipt = request.content.clone();
        let compact_receipt = match host_id {
            HostId::Remote(iid) => self
                .remote_host_capabilities(iid)
                .is_some_and(|c| c.compact_editor_save),
            HostId::Local => false,
        };
        let saved = match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::EditorSave {
                project_id: project_id.to_owned(),
                request,
                as_typed,
                compact_receipt,
            },
        )? {
            WorkspaceOpResponse::EditorSave(saved) => saved,
            WorkspaceOpResponse::EditorSaveReceipt(receipt) => {
                receipt.into_save_result(content_for_receipt)
            }
            _ => {
                return Err(AppError::InvalidRequest(
                    "unexpected EditorSave response".into(),
                ));
            }
        };
        self.shared_diff_cache()
            .invalidate_resource(host_id, project_id, &resource);
        self.refresh_repo_state(host_id, project_id, RefreshReason::WorkspaceEdit);
        Ok(saved)
    }

    pub(super) fn remote_save_editor_text_as(
        &self,
        host_id: HostId,
        project_id: &str,
        request: BufferRebaseRequest,
    ) -> AppResult<EditorSaveResult> {
        let op = WorkspaceOpRequest::EditorSaveAs {
            project_id: project_id.to_owned(),
            request,
        };
        let WorkspaceOpResponse::EditorSave(saved) = self.remote_workspace_op(host_id, op)? else {
            return Err(AppError::InvalidRequest(
                "unexpected EditorSaveAs response".into(),
            ));
        };
        self.refresh_repo_state(host_id, project_id, RefreshReason::WorkspaceEdit);
        Ok(saved)
    }

    pub(super) fn remote_workspace_value<T: DeserializeOwned>(
        &self,
        host_id: HostId,
        op: WorkspaceOpRequest,
    ) -> AppResult<T> {
        let WorkspaceOpResponse::Value { json } = self.remote_workspace_op(host_id, op)? else {
            return Err(AppError::InvalidRequest(
                "unexpected WorkspaceOp response".into(),
            ));
        };
        serde_json::from_value(json).map_err(unreadable)
    }

    pub(super) fn remote_check_folder_can_be_trashed(
        &self,
        host_id: HostId,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<()> {
        self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::CheckFolderCanBeTrashed {
                project_id: project_id.to_owned(),
                resource: resource.clone(),
            },
        )?;
        Ok(())
    }

    pub(super) fn remote_rebase_editor_document(
        &self,
        host_id: HostId,
        project_id: &str,
        request: BufferRebaseRequest,
    ) -> AppResult<EditorSaveResult> {
        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::EditorRebase {
                project_id: project_id.to_owned(),
                request,
            },
        )? {
            WorkspaceOpResponse::EditorRebase(saved) => {
                self.refresh_repo_state(host_id, project_id, RefreshReason::WorkspaceEdit);
                Ok(saved)
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected EditorRebase response".into(),
            )),
        }
    }

    pub(super) fn remote_create_workspace_entry(
        &self,
        host_id: HostId,
        project_id: &str,
        parent: &ResourceRef,
        name: &str,
        kind: WorkspaceEntryCreateKind,
    ) -> AppResult<ResourceRef> {
        let created = ResourceRef {
            root_id: parent.root_id.clone(),
            relative_path: join_rel(&parent.relative_path, name)?,
        };
        let _ = self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::Create {
                project_id: project_id.to_owned(),
                resource: created.clone(),
                kind,
            },
        )?;
        self.refresh_repo_state(host_id, project_id, RefreshReason::WorkspaceEdit);
        Ok(created)
    }

    pub(super) fn remote_rename_workspace_entry(
        &self,
        host_id: HostId,
        project_id: &str,
        resource: &ResourceRef,
        new_name: &str,
    ) -> AppResult<ResourceRef> {
        let to = ResourceRef {
            root_id: resource.root_id.clone(),
            relative_path: sibling_rel(&resource.relative_path, new_name)?,
        };
        let _ = self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::Rename {
                project_id: project_id.to_owned(),
                from: resource.clone(),
                to: to.clone(),
            },
        )?;
        self.refresh_repo_state(host_id, project_id, RefreshReason::WorkspaceEdit);
        Ok(to)
    }

    pub(super) fn remote_trash_workspace_resource(
        &self,
        host_id: HostId,
        project_id: &str,
        resource: &ResourceRef,
        is_directory: bool,
    ) -> AppResult<()> {
        let was_there: bool = self.remote_workspace_value(
            host_id,
            WorkspaceOpRequest::Trash {
                project_id: project_id.to_owned(),
                resource: resource.clone(),
                is_directory,
            },
        )?;
        self.refresh_repo_state(host_id, project_id, RefreshReason::WorkspaceEdit);
        if !was_there {
            return Err(AppError::Io(ErrorKind::NotFound.into()));
        }
        Ok(())
    }
}
