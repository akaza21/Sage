//! Remote workspace search, quick-open, directory browsing, and unsaved-buffer helpers.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{
    BufferRebaseRequest, BufferSnapshotRequest, EditorDocument, EditorSaveResult,
};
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
use sage_workspace::search::replace::{ReplaceSpec, ShownMatches};
use sage_workspace::search::{
    SearchControl, WorkspaceSearchMatch, WorkspaceSearchOptions, WorkspaceSearchOutcome,
};

use super::host_router_git::on_wire;
use super::host_router_workspace::remote_unsupported;
use super::remote_hosts::transport::lock;
use super::{BackendRuntime, FileQuery, ReplaceReport, ReplacedFile};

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
    ) -> AppResult<(Vec<WorkspaceSearchMatch>, bool)> {
        match self.remote_workspace_op(
            host_id,
            WorkspaceOpRequest::Search {
                project_id: project_id.to_owned(),
                query: query.to_owned(),
                options: on_wire(options)?,
            },
        )? {
            WorkspaceOpResponse::Search { hits, truncated } => {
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

    pub fn keep_unsaved_text(
        &self,
        project_id: &str,
        request: BufferSnapshotRequest,
        latest_revision: &AtomicU64,
    ) -> AppResult<()> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let _one_at_a_time = lock(&self.inner.remote_hosts.keeping_unsaved);
            if latest_revision.load(Ordering::Acquire) != request.revision {
                return Ok(());
            }
            let project_id = project_id.to_owned();
            let op = WorkspaceOpRequest::KeepUnsavedText {
                project_id,
                request,
            };
            return self.remote_workspace_value(host, op);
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
            let _one_at_a_time = lock(&self.inner.remote_hosts.keeping_unsaved);
            if latest_revision.load(Ordering::Acquire) != revision {
                return Ok(());
            }
            return self.discard_unsaved_text(project_id, resource);
        }
        self.inner
            .engine
            .forget_unsaved_text(project_id, resource, revision, latest_revision)
    }

    pub fn quit_without_saving(&self, files: &[(String, ResourceRef)]) {
        let is_local = |file: &(String, ResourceRef)| self.host_for_project(&file.0).is_local();
        let (local, remote): (Vec<_>, Vec<_>) = files.iter().cloned().partition(is_local);
        for (project_id, file) in remote {
            if let Err(error) = self.discard_unsaved_text(&project_id, &file) {
                tracing::warn!(%error, "a copy of unsaved text stays on another computer");
            }
        }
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

    pub fn replace_in_files(
        &self,
        project_id: &str,
        spec: &ReplaceSpec,
        files: Vec<(ShownMatches, String)>,
        cancel: &AtomicBool,
    ) -> AppResult<ReplaceReport> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            return self.remote_replace_in_files(host, project_id, spec, files, cancel);
        }
        self.inner
            .engine
            .replace_in_files(project_id, spec, files, cancel)
    }

    fn remote_replace_in_files(
        &self,
        host: HostId,
        project_id: &str,
        spec: &ReplaceSpec,
        files: Vec<(ShownMatches, String)>,
        cancel: &AtomicBool,
    ) -> AppResult<ReplaceReport> {
        let spec = on_wire(spec)?;
        let mut report = ReplaceReport::default();
        for (shown, fingerprint) in files {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            let matches = shown.replaced.iter();
            let op = WorkspaceOpRequest::ReplaceInFile {
                project_id: project_id.to_owned(),
                spec: spec.clone(),
                resource: shown.resource.clone(),
                matches: matches.map(|(&(line, at), &yes)| (line, at, yes)).collect(),
                fingerprint,
            };
            match self.remote_workspace_value::<ReplaceReport>(host, op) {
                Ok(done) => {
                    report.replaced.extend(done.replaced);
                    report.skipped.extend(done.skipped);
                }
                Err(error) => report
                    .skipped
                    .push((shown.resource, error.public_message())),
            }
        }
        Ok(report)
    }

    pub fn undo_replace(
        &self,
        project_id: &str,
        files: Vec<ReplacedFile>,
    ) -> Vec<(ReplacedFile, String)> {
        let host = self.host_for_project(project_id);
        if host.is_remote() {
            let undo = |file: ReplacedFile| {
                let undone = on_wire(&file).and_then(|sent| {
                    let project_id = project_id.to_owned();
                    let op = WorkspaceOpRequest::UndoReplace {
                        project_id,
                        file: sent,
                    };
                    self.remote_workspace_value::<Option<String>>(host, op)
                });
                let why = undone.unwrap_or_else(|error| Some(error.public_message()));
                why.map(|why| (file, why))
            };
            return files.into_iter().filter_map(undo).collect();
        }
        self.inner.engine.undo_replace(project_id, files)
    }

    pub fn file_in_project(&self, project_id: &str, path: &Path) -> AppResult<ResourceRef> {
        if self.host_for_project(project_id).is_remote() {
            return Err(remote_unsupported("Choosing a file on this computer"));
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
                    self.remote_search_workspace(host, project_id, query, options)?;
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
}
