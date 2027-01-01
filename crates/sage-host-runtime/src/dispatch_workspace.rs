//! Workspace RPC dispatch and cooperative search cancel-on-drop guard (`#1399`–`#1402`, `#1407`, `#1419`).

mod editor;
mod transfer;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64};

use sage_core::error::AppResult;
use sage_host_protocol::id::RemotePath;
use sage_host_protocol::rpc::{
    HostRpcError, WireProjectRootPath, WireRankedFile, WorkspaceEntryCreateKind,
    WorkspaceOpRequest, WorkspaceOpResponse, WorkspaceSearchHitWire,
};
use sage_workbench_store::ProjectRegistryStore;
use sage_workspace::path_index::query::Outcome;
use sage_workspace::search::replace::{ReplaceSpec, ShownMatches};
use sage_workspace::search::{SearchControl, WorkspaceSearchOptions};

use crate::engine_dto_types::FileQuery;
use crate::git_wire_repository::{read, sent};
use crate::local_engine::{LocalHostEngine, map_app_error};

/// Cancels an in-flight `WorkspaceOpRequest::Search` immediately when the async
/// RPC task is dropped (e.g., on `WireFrame::RpcCancel` or client disconnect, `#1407`).
pub(crate) struct SearchCancelOnDrop {
    control: Option<SearchControl>,
}

impl SearchCancelOnDrop {
    pub(crate) fn for_request(op: &WorkspaceOpRequest) -> Self {
        let control = matches!(op, WorkspaceOpRequest::Search { .. }).then(SearchControl::default);
        Self { control }
    }

    pub(crate) fn control(&self) -> Option<SearchControl> {
        self.control.clone()
    }

    pub(crate) fn disarm(&mut self) {
        self.control = None;
    }
}

impl Drop for SearchCancelOnDrop {
    fn drop(&mut self) {
        if let Some(control) = self.control.take() {
            control.cancel();
        }
    }
}

fn answer<T: serde::Serialize>(result: AppResult<T>) -> Result<WorkspaceOpResponse, HostRpcError> {
    sent(result).map(|json| WorkspaceOpResponse::Value { json })
}

impl LocalHostEngine {
    pub(crate) fn handle_workspace_op(
        &self,
        client_id: &str,
        op: WorkspaceOpRequest,
        search_control: Option<SearchControl>,
    ) -> Result<WorkspaceOpResponse, HostRpcError> {
        match op {
            WorkspaceOpRequest::Browse {
                project_id,
                root_id,
                relative_path,
                force_refresh,
            } => {
                let listing = self
                    .list_directory_with_refresh(
                        &project_id,
                        &root_id,
                        &relative_path,
                        force_refresh,
                    )
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::Browse(listing))
            }
            WorkspaceOpRequest::Create {
                project_id,
                resource,
                kind,
            } => {
                let parent = sage_domain::resource::ResourceRef {
                    root_id: resource.root_id.clone(),
                    relative_path: Path::new(&resource.relative_path)
                        .parent()
                        .map(|p| p.to_string_lossy().replace('\\', "/"))
                        .unwrap_or_default(),
                };
                let basename = Path::new(&resource.relative_path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                match kind {
                    WorkspaceEntryCreateKind::File => {
                        self.create_workspace_file(&project_id, &parent, basename)
                    }
                    WorkspaceEntryCreateKind::Directory => {
                        self.create_workspace_folder(&project_id, &parent, basename)
                    }
                }
                .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::Ack)
            }
            WorkspaceOpRequest::Rename {
                project_id,
                from,
                to,
            } => {
                let basename = Path::new(&to.relative_path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                self.rename_workspace_entry(&project_id, &from, basename)
                    .map_err(map_app_error)?;
                self.inner
                    .editor_open_cache
                    .invalidate_resource(&project_id, &from);
                self.inner
                    .editor_open_cache
                    .invalidate_resource(&project_id, &to);
                Ok(WorkspaceOpResponse::Ack)
            }
            WorkspaceOpRequest::Trash {
                project_id,
                resource,
                is_directory,
            } => {
                self.inner
                    .editor_open_cache
                    .invalidate_resource(&project_id, &resource);
                answer(self.trash_if_there(&project_id, &resource, is_directory))
            }
            WorkspaceOpRequest::ReadText {
                project_id,
                resource,
            } => {
                let file = self
                    .read_text_file(&project_id, &resource)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::ReadText(file))
            }
            WorkspaceOpRequest::ReadImage {
                project_id,
                resource,
            } => {
                let bytes = self
                    .read_image_file(&project_id, &resource)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::ReadImage { bytes })
            }
            WorkspaceOpRequest::ReadPreview {
                project_id,
                resource,
                offset,
                max_bytes,
            } => {
                let chunk = self
                    .read_workspace_preview(&project_id, &resource, offset, max_bytes as usize)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::PreviewChunk {
                    bytes: chunk.bytes,
                    total_bytes: chunk.total_bytes,
                    mime: chunk.mime,
                    is_text: chunk.is_text,
                    eof: chunk.eof,
                    version_tag: chunk.version_tag,
                })
            }
            op @ (WorkspaceOpRequest::EditorOpen { .. }
            | WorkspaceOpRequest::EditorSave { .. }
            | WorkspaceOpRequest::EditorSaveRanges { .. }
            | WorkspaceOpRequest::EditorSaveAs { .. }
            | WorkspaceOpRequest::EditorFileOnDisk { .. }
            | WorkspaceOpRequest::EditorRebase { .. }
            | WorkspaceOpRequest::EditorDiscard { .. }) => {
                self::editor::handle_editor_workspace_op(self, client_id, op)
            }
            op @ (WorkspaceOpRequest::EditorOpenTransferBegin { .. }
            | WorkspaceOpRequest::EditorOpenTransferChunk { .. }
            | WorkspaceOpRequest::EditorSaveTransferBegin { .. }
            | WorkspaceOpRequest::EditorSaveTransferChunk { .. }
            | WorkspaceOpRequest::EditorSaveTransferCommit { .. }
            | WorkspaceOpRequest::EditorTransferCancel { .. }) => {
                self::transfer::handle_editor_transfer_op(self, client_id, op)
            }
            WorkspaceOpRequest::KeepUnsavedText {
                project_id,
                request,
            } => {
                let latest = AtomicU64::new(request.revision);
                answer(self.keep_unsaved_text(&project_id, request, &latest))
            }
            WorkspaceOpRequest::MoveFile {
                project_id,
                from,
                to_folder,
            } => {
                self.inner
                    .editor_open_cache
                    .invalidate_resource(&project_id, &from);
                answer(self.move_workspace_file(&project_id, &from, &to_folder))
            }
            WorkspaceOpRequest::CopyFile {
                project_id,
                from,
                to_folder,
            } => answer(self.copy_workspace_file(&project_id, &from, &to_folder)),
            WorkspaceOpRequest::ReplaceInFile {
                project_id,
                spec,
                resource,
                matches,
                fingerprint,
                undo_room,
            } => {
                self.inner
                    .editor_open_cache
                    .invalidate_resource(&project_id, &resource);
                let spec: ReplaceSpec = read(spec)?;
                let replaced = matches.into_iter();
                let shown = ShownMatches {
                    resource,
                    replaced: replaced.map(|(line, at, yes)| ((line, at), yes)).collect(),
                };
                let files = vec![(shown, fingerprint)];
                answer(self.replace_in_files(
                    &project_id,
                    &spec,
                    files,
                    undo_room,
                    &AtomicBool::new(false),
                ))
            }
            WorkspaceOpRequest::UndoReplace { project_id, file } => {
                let replaced: crate::workspace_replace::ReplacedFile = read(file)?;
                self.inner
                    .editor_open_cache
                    .invalidate_resource(&project_id, &replaced.resource);
                let skipped = self.undo_replace(&project_id, vec![replaced]);
                answer(Ok(skipped.into_iter().next().map(|(_, why)| why)))
            }
            WorkspaceOpRequest::CheckFolderCanBeTrashed {
                project_id,
                resource,
            } => {
                self.check_folder_can_be_trashed(&project_id, &resource)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::Ack)
            }
            WorkspaceOpRequest::Search {
                project_id,
                query,
                options,
            } => {
                let options: WorkspaceSearchOptions = read(options)?;
                let control = search_control.unwrap_or_default();
                if control.is_cancelled() {
                    return Ok(WorkspaceOpResponse::Search {
                        hits: Vec::new(),
                        truncated: false,
                    });
                }
                let (hits, truncated) = self
                    .search_workspace(&project_id, &query, &options, &control)
                    .map_err(map_app_error)?;
                if control.is_cancelled() {
                    return Ok(WorkspaceOpResponse::Search {
                        hits: Vec::new(),
                        truncated: false,
                    });
                }
                let hits = hits
                    .into_iter()
                    .map(|h| WorkspaceSearchHitWire {
                        resource: h.resource,
                        line: h.line_number,
                        column: h.column_number,
                        line_text: h.preview,
                        preview_match: Some(h.preview_match),
                        fingerprint: h.fingerprint,
                    })
                    .collect();
                Ok(WorkspaceOpResponse::Search { hits, truncated })
            }
            WorkspaceOpRequest::FindFiles {
                project_id,
                text,
                limit,
                recent,
            } => {
                let query = FileQuery {
                    text,
                    limit: if limit == 0 { 100 } else { limit.min(500) },
                    recent,
                    ..Default::default()
                };
                let outcome = self
                    .find_files(&project_id, &query)
                    .map_err(map_app_error)?;
                let (results, files, truncated) = match outcome {
                    Outcome::Ready {
                        results,
                        files,
                        truncated,
                        ..
                    } => (
                        results
                            .into_iter()
                            .map(|r| WireRankedFile {
                                root_id: r.root_id,
                                relative_path: r.relative_path,
                                positions: r.positions,
                            })
                            .collect(),
                        files,
                        truncated,
                    ),
                    Outcome::Superseded => {
                        return Err(HostRpcError::HostBusy {
                            message: "another search replaced this one".into(),
                        });
                    }
                };
                Ok(WorkspaceOpResponse::FoundFiles {
                    results,
                    files,
                    truncated,
                })
            }
            WorkspaceOpRequest::QuickOpenIndex { project_id } => {
                let entries = self
                    .list_workspace_files_bounded(&project_id)
                    .map_err(map_app_error)?;
                let (list, truncated) = entries.unwrap_or_default();
                Ok(WorkspaceOpResponse::QuickOpenIndex {
                    entries: list.into_iter().map(|e| e.resource).collect(),
                    truncated,
                })
            }
            WorkspaceOpRequest::ClassifyWorkspacePaths { project_id, paths } => {
                let results = self
                    .classify_workspace_paths(&project_id, paths)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::ClassifiedPaths { results })
            }
            WorkspaceOpRequest::ProjectRootPaths { project_id } => {
                let records = self
                    .database()
                    .root_records(&project_id)
                    .map_err(map_app_error)?;
                let mut roots = Vec::with_capacity(records.len());
                for record in records {
                    let path = RemotePath::new(record.absolute_path.to_string_lossy().into_owned())
                        .map_err(|err| HostRpcError::InvalidRequest {
                            message: err.to_string(),
                        })?;
                    roots.push(WireProjectRootPath {
                        root_id: record.id,
                        path,
                    });
                }
                Ok(WorkspaceOpResponse::RootPaths { roots })
            }
            WorkspaceOpRequest::ListRemoteDirs { path } => {
                crate::remote_dirs::list_remote_dirs(path)
            }
        }
    }
}
