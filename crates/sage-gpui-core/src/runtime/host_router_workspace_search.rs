//! Remote workspace search, quick-open, directory browsing, and unsaved-buffer helpers.

use std::path::Path;
use std::time::Duration;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{BufferRebaseRequest, EditorDocument, EditorSaveResult};
use sage_domain::project::WorkspaceEntry;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{HostId, RemotePath};
use sage_host_protocol::rpc::{
    HostRequest, HostResponse, RemoteDirEntry, WorkspaceOpRequest, WorkspaceOpResponse,
};
use sage_workspace::path_index::{
    Readied,
    query::{Outcome, Ranked},
};
use sage_workspace::search::{
    SearchControl, WorkspaceSearchMatch, WorkspaceSearchOptions, WorkspaceSearchOutcome,
};

use super::remote_answers::{on_wire, remote_unsupported};
use super::{BackendRuntime, FileQuery};

fn validated_preview_match(
    preview: &str,
    wire_range: Option<std::ops::Range<usize>>,
) -> std::ops::Range<usize> {
    if let Some(range) = wire_range
        && range.start <= range.end
        && range.end <= preview.len()
        && preview.is_char_boundary(range.start)
        && preview.is_char_boundary(range.end)
    {
        return range;
    }
    0..0
}

fn decode_remote_dirs(
    resp: HostResponse,
) -> AppResult<(RemotePath, Option<RemotePath>, Vec<RemoteDirEntry>)> {
    match resp {
        HostResponse::WorkspaceOp(WorkspaceOpResponse::RemoteDirs {
            current,
            parent,
            entries,
        }) => Ok((current, parent, entries)),
        _ => Err(AppError::InvalidRequest(
            "unexpected ListRemoteDirs response".into(),
        )),
    }
}

impl BackendRuntime {
    pub async fn list_remote_dirs_on_host(
        &self,
        host_id: HostId,
        path: Option<RemotePath>,
    ) -> AppResult<(RemotePath, Option<RemotePath>, Vec<RemoteDirEntry>)> {
        let resp = self
            .call_host(
                host_id,
                HostRequest::WorkspaceOp(WorkspaceOpRequest::ListRemoteDirs { path }),
            )
            .await?;
        decode_remote_dirs(resp)
    }

    pub(super) fn remote_search_workspace(
        &self,
        host_id: HostId,
        project_id: &str,
        query: &str,
        options: &WorkspaceSearchOptions,
        control: &SearchControl,
    ) -> AppResult<(Vec<WorkspaceSearchMatch>, bool)> {
        if control.is_cancelled() {
            return Ok((Vec::new(), false));
        }
        let req = HostRequest::WorkspaceOp(WorkspaceOpRequest::Search {
            project_id: project_id.to_owned(),
            query: query.to_owned(),
            options: on_wire(options)?,
        });
        let cancelled = control.cancelled();
        let resp = self.tokio_handle().block_on(async {
            tokio::select! {
                biased;
                () = cancelled => Ok(None),
                ans = self.call_host(host_id, req) => ans.map(Some),
            }
        })?;
        let Some(resp) = resp else {
            return Ok((Vec::new(), false));
        };
        match resp {
            HostResponse::WorkspaceOp(WorkspaceOpResponse::Search { hits, truncated }) => {
                let out = hits
                    .into_iter()
                    .map(|h| {
                        let preview_match = validated_preview_match(&h.line_text, h.preview_match);
                        WorkspaceSearchMatch {
                            resource: h.resource,
                            line_number: h.line,
                            column_number: h.column,
                            preview: h.line_text,
                            preview_match,
                            fingerprint: h.fingerprint,
                        }
                    })
                    .collect();
                Ok((out, truncated))
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected Search response".into(),
            )),
        }
    }

    pub(super) fn remote_list_workspace_files_bounded(
        &self,
        host_id: HostId,
        project_id: &str,
    ) -> AppResult<Option<(Vec<WorkspaceEntry>, bool)>> {
        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::QuickOpenIndex {
                project_id: project_id.to_owned(),
            },
        )? {
            WorkspaceOpResponse::QuickOpenIndex { entries, truncated } => {
                let list = entries
                    .into_iter()
                    .map(|resource| {
                        let name = resource
                            .relative_path
                            .rsplit('/')
                            .next()
                            .unwrap_or(&resource.relative_path)
                            .to_owned();
                        WorkspaceEntry {
                            name,
                            resource,
                            kind: "file".to_owned(),
                            byte_len: None,
                            ignored: false,
                        }
                    })
                    .collect();
                Ok(Some((list, truncated)))
            }
            _ => Err(AppError::InvalidRequest(
                "unexpected QuickOpenIndex response".into(),
            )),
        }
    }

    pub(super) fn remote_find_files(
        &self,
        host_id: HostId,
        project_id: &str,
        query: &FileQuery,
    ) -> AppResult<Outcome> {
        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::FindFiles {
                project_id: project_id.to_owned(),
                text: query.text.clone(),
                limit: query.limit,
                recent: query.recent.clone(),
            },
        )? {
            WorkspaceOpResponse::FoundFiles {
                results,
                files,
                truncated,
            } => Ok(Outcome::Ready {
                results: results
                    .into_iter()
                    .map(|r| Ranked {
                        root_id: r.root_id,
                        relative_path: r.relative_path,
                        positions: r.positions,
                    })
                    .collect(),
                files,
                truncated,
                heap_bytes: 0,
                readied: Readied {
                    built: false,
                    refreshing: false,
                    took: Duration::ZERO,
                },
            }),
            _ => Err(AppError::InvalidRequest(
                "unexpected FindFiles response".into(),
            )),
        }
    }

    pub fn finish_interrupted_saves(&self) {
        self.inner.engine.finish_interrupted_saves();
    }

    pub fn discard_editor_document(
        &self,
        project_id: &str,
        resource: &ResourceRef,
    ) -> AppResult<EditorDocument> {
        let host = self.host_for_project(project_id);
        let res = match host {
            HostId::Local => self
                .inner
                .engine
                .discard_editor_document(project_id, resource),
            remote => {
                let _ = self.remote_workspace_op(
                    remote,
                    WorkspaceOpRequest::EditorDiscard {
                        project_id: project_id.to_owned(),
                        resource: resource.clone(),
                    },
                )?;
                self.remote_open_editor_document(remote, project_id, resource)
            }
        };
        if res.is_ok() {
            self.shared_diff_cache()
                .invalidate_resource(host, project_id, resource);
        }
        res
    }

    pub fn discard_unsaved_text(&self, project_id: &str, resource: &ResourceRef) -> AppResult<()> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.discard_unsaved_text(project_id, resource),
            host => {
                let _ = self.remote_workspace_op(
                    host,
                    WorkspaceOpRequest::EditorDiscard {
                        project_id: project_id.to_owned(),
                        resource: resource.clone(),
                    },
                )?;
                Ok(())
            }
        }
    }

    pub fn file_in_project(&self, project_id: &str, path: &Path) -> AppResult<ResourceRef> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Choosing a file on this device"));
        }
        self.inner.engine.file_in_project(project_id, path)
    }

    pub fn save_editor_text_as(
        &self,
        project_id: &str,
        request: BufferRebaseRequest,
    ) -> AppResult<EditorSaveResult> {
        let resource = request.resource.clone();
        match self.host_for_project(project_id) {
            HostId::Local => {
                let saved = self.inner.engine.save_editor_text_as(project_id, request)?;
                self.shared_diff_cache()
                    .invalidate_resource(HostId::Local, project_id, &resource);
                Ok(saved)
            }
            host => self.remote_save_as_checked(host, project_id, request),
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
            host => self.remote_search_workspace(host, project_id, query, options, control),
        }
    }

    pub fn search_workspace_detailed(
        &self,
        project_id: &str,
        query: &str,
        options: &WorkspaceSearchOptions,
        control: &SearchControl,
    ) -> AppResult<WorkspaceSearchOutcome> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .search_workspace_detailed(project_id, query, options, control),
            host => {
                let (matches, truncated) =
                    self.remote_search_workspace(host, project_id, query, options, control)?;
                Ok(WorkspaceSearchOutcome {
                    matches,
                    truncated,
                    limit_reason: None,
                })
            }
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

    pub fn list_directory_with_refresh(
        &self,
        project_id: &str,
        root_id: &str,
        relative_path: &str,
        force_refresh: bool,
    ) -> AppResult<sage_domain::project::DirectoryListing> {
        match self.host_for_project(project_id) {
            HostId::Local => self.inner.engine.list_directory_with_refresh(
                project_id,
                root_id,
                relative_path,
                force_refresh,
            ),
            host => {
                self.remote_list_directory(host, project_id, root_id, relative_path, force_refresh)
            }
        }
    }

    pub fn list_directories_with_refresh(
        &self,
        project_id: &str,
        dirs: &[(String, String)],
        force_refresh: bool,
    ) -> Vec<((String, String), sage_host_runtime::DirListOutcome)> {
        match self.host_for_project(project_id) {
            HostId::Local => {
                self.inner
                    .engine
                    .list_directories_with_refresh(project_id, dirs, force_refresh)
            }
            host => dirs
                .iter()
                .map(|(root_id, rel)| {
                    let res = self
                        .remote_list_directory(host, project_id, root_id, rel, force_refresh)
                        .map_err(sage_host_runtime::dir_list_error);
                    ((root_id.clone(), rel.clone()), res)
                })
                .collect(),
        }
    }

    pub fn explorer_dir_generation(&self, project_id: &str) -> Option<u64> {
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .repo_state()
                .explorer_dir_generation(project_id),
            HostId::Remote(_) => None,
        }
    }
}
