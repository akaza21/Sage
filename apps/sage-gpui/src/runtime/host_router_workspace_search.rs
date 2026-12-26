//! Remote workspace search, quick-open, directory browsing, and unsaved-buffer helpers.

use std::sync::atomic::AtomicU64;
use std::time::Duration;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{BufferSnapshotRequest, EditorDocument};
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
use sage_workspace::search::{WorkspaceSearchMatch, WorkspaceSearchOptions};

use super::{BackendRuntime, FileQuery};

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
    ) -> AppResult<(Vec<WorkspaceSearchMatch>, bool)> {
        let include_glob =
            (!options.include_patterns.is_empty()).then(|| options.include_patterns.join(","));
        let exclude_glob =
            (!options.exclude_patterns.is_empty()).then(|| options.exclude_patterns.join(","));
        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::Search {
                project_id: project_id.to_owned(),
                query: query.to_owned(),
                case_sensitive: options.case_sensitive,
                regex: options.use_regex,
                include_glob,
                exclude_glob,
            },
        )? {
            WorkspaceOpResponse::Search { hits, truncated } => {
                let q_len = query.len().max(1);
                let out = hits
                    .into_iter()
                    .map(|h| {
                        let start =
                            h.column.saturating_sub(1).min(h.line_text.len() as u32) as usize;
                        let end = (start + q_len).min(h.line_text.len());
                        WorkspaceSearchMatch {
                            resource: h.resource,
                            line_number: h.line,
                            column_number: h.column,
                            preview: h.line_text,
                            preview_match: start..end,
                            fingerprint: String::new(),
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
        let (entries, truncated) = self
            .remote_list_workspace_files_bounded(host_id, project_id)?
            .unwrap_or_default();
        let needle = query.text.trim().to_ascii_lowercase();
        let limit = if query.limit == 0 { 100 } else { query.limit };
        let total = entries.len();
        let mut results = Vec::new();
        for entry in entries {
            let rel = &entry.resource.relative_path;
            let lower = rel.to_ascii_lowercase();
            let matched = needle.is_empty() || lower.contains(&needle);
            if matched {
                let positions = if needle.is_empty() {
                    Vec::new()
                } else if let Some(idx) = lower.find(&needle) {
                    (idx..idx + needle.len()).map(|i| i as u32).collect()
                } else {
                    Vec::new()
                };
                results.push(Ranked {
                    root_id: entry.resource.root_id,
                    relative_path: entry.resource.relative_path,
                    positions,
                });
                if results.len() >= limit {
                    break;
                }
            }
        }
        Ok(Outcome::Ready {
            results,
            files: total,
            truncated,
            heap_bytes: 0,
            readied: Readied {
                built: false,
                refreshing: false,
                took: Duration::ZERO,
            },
        })
    }

    pub fn keep_unsaved_text(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
        latest_revision: &AtomicU64,
    ) -> AppResult<()> {
        if self.host_for_project(project_id).is_remote() {
            return Ok(());
        }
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
        if self.host_for_project(project_id).is_remote() {
            return Ok(());
        }
        self.inner
            .engine
            .forget_unsaved_text(project_id, resource, revision, latest_revision)
    }

    pub fn quit_without_saving(&self, files: &[(String, ResourceRef)]) {
        let local: Vec<_> = files
            .iter()
            .filter(|(pid, _)| self.host_for_project(pid).is_local())
            .cloned()
            .collect();
        if !local.is_empty() {
            self.inner.engine.quit_without_saving(&local);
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
        match self.host_for_project(project_id) {
            HostId::Local => self
                .inner
                .engine
                .discard_editor_document(project_id, resource),
            host => {
                let _ = self.remote_workspace_op(
                    host,
                    WorkspaceOpRequest::EditorDiscard {
                        project_id: project_id.to_owned(),
                        resource: resource.clone(),
                    },
                )?;
                self.remote_open_editor_document(host, project_id, resource)
            }
        }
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
}
