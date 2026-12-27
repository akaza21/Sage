//! Workspace RPC dispatch and `StagePromptAttachment` bounded staging registry.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64};

use sage_core::error::AppResult;
use sage_host_protocol::id::RemotePath;
use sage_host_protocol::rpc::{
    HostRpcError, RemoteDirEntry, WireProjectRootPath, WireRankedFile, WorkspaceEntryCreateKind,
    WorkspaceOpRequest, WorkspaceOpResponse, WorkspaceSearchHitWire,
};
use sage_workbench_store::ProjectRegistryStore;
use sage_workspace::path_index::query::Outcome;
use sage_workspace::search::replace::{ReplaceSpec, ShownMatches};
use sage_workspace::search::{SearchControl, WorkspaceSearchOptions};

use crate::engine_dto_types::FileQuery;
use crate::git_wire_repository::{read, sent};
use crate::local_engine::{LocalHostEngine, map_app_error};

pub(crate) fn expand_remote_path(raw: &str) -> Result<PathBuf, HostRpcError> {
    let trimmed = raw.trim();
    if trimmed == "~" {
        std::env::home_dir().ok_or_else(|| HostRpcError::NotFound {
            message: "Could not determine the home folder on the remote computer.".into(),
        })
    } else if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        Ok(std::env::home_dir()
            .ok_or_else(|| HostRpcError::NotFound {
                message: "Could not determine the home folder on the remote computer.".into(),
            })?
            .join(rest))
    } else {
        Ok(PathBuf::from(trimmed))
    }
}

fn answer<T: serde::Serialize>(result: AppResult<T>) -> Result<WorkspaceOpResponse, HostRpcError> {
    sent(result).map(|json| WorkspaceOpResponse::Value { json })
}

impl LocalHostEngine {
    pub(crate) fn handle_workspace_op(
        &self,
        op: WorkspaceOpRequest,
    ) -> Result<WorkspaceOpResponse, HostRpcError> {
        match op {
            WorkspaceOpRequest::Browse {
                project_id,
                root_id,
                relative_path,
            } => {
                let listing = self
                    .list_directory(&project_id, &root_id, &relative_path)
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
                Ok(WorkspaceOpResponse::Ack)
            }
            WorkspaceOpRequest::Trash {
                project_id,
                resource,
                is_directory,
            } => {
                self.trash_workspace_resource(&project_id, &resource, is_directory)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::Ack)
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
            WorkspaceOpRequest::EditorOpen {
                project_id,
                resource,
            } => {
                let doc = self
                    .open_editor_document(&project_id, &resource)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::EditorDocument(doc))
            }
            WorkspaceOpRequest::EditorSave {
                project_id,
                request,
                as_typed,
            } => {
                let saved = if as_typed {
                    self.save_editor_text_as_typed(&project_id, request)
                } else {
                    self.save_editor_document(&project_id, request)
                }
                .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::EditorSave(saved))
            }
            WorkspaceOpRequest::EditorSaveAs {
                project_id,
                request,
            } => {
                let saved = self
                    .save_editor_text_as(&project_id, request)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::EditorSave(saved))
            }
            WorkspaceOpRequest::EditorFileOnDisk {
                project_id,
                resource,
            } => {
                let ver = self
                    .editor_file_on_disk(&project_id, &resource)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::DocumentVersion(ver))
            }
            WorkspaceOpRequest::EditorRebase {
                project_id,
                request,
            } => {
                let saved = self
                    .rebase_and_save_editor_document(&project_id, request)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::EditorRebase(saved))
            }
            WorkspaceOpRequest::EditorDiscard {
                project_id,
                resource,
            } => {
                self.discard_unsaved_text(&project_id, &resource)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::Ack)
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
            } => answer(self.move_workspace_file(&project_id, &from, &to_folder)),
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
            } => {
                let spec: ReplaceSpec = read(spec)?;
                let replaced = matches.into_iter();
                let shown = ShownMatches {
                    resource,
                    replaced: replaced.map(|(line, at, yes)| ((line, at), yes)).collect(),
                };
                let files = vec![(shown, fingerprint)];
                answer(self.replace_in_files(&project_id, &spec, files, &AtomicBool::new(false)))
            }
            WorkspaceOpRequest::UndoReplace { project_id, file } => {
                let skipped = self.undo_replace(&project_id, vec![read(file)?]);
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
                let control = SearchControl::default();
                let (hits, truncated) = self
                    .search_workspace(&project_id, &query, &options, &control)
                    .map_err(map_app_error)?;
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
                    Outcome::Superseded => (Vec::new(), 0, false),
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
            WorkspaceOpRequest::ListRemoteDirs { path } => list_remote_dirs(path),
        }
    }
}

fn list_remote_dirs(path: Option<RemotePath>) -> Result<WorkspaceOpResponse, HostRpcError> {
    const MAX_REMOTE_DIRS: usize = 500;
    let target = match path {
        Some(raw) if !raw.as_str().trim().is_empty() => expand_remote_path(raw.as_str())?,
        _ => std::env::home_dir()
            .or_else(|| std::env::current_dir().ok())
            .ok_or_else(|| HostRpcError::NotFound {
                message: "Could not determine a starting folder on the remote computer.".into(),
            })?,
    };
    let canonical =
        sage_core::win32_path::simplified(&std::fs::canonicalize(&target).unwrap_or(target));
    if !canonical.is_dir() {
        return Err(HostRpcError::NotFound {
            message: format!("Folder does not exist: {}", canonical.display()),
        });
    }
    let read_dir = std::fs::read_dir(&canonical).map_err(|err| HostRpcError::InvalidRequest {
        message: format!("Could not read folder {}: {err}", canonical.display()),
    })?;
    let mut entries = Vec::new();
    for item in read_dir.flatten() {
        let Ok(ft) = item.file_type() else {
            continue;
        };
        let is_dir = ft.is_dir() || (ft.is_symlink() && item.path().is_dir());
        if !is_dir {
            continue;
        }
        let name = item.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }
        let clean_path = sage_core::win32_path::simplified(&item.path());
        let Ok(entry_path) = RemotePath::new(clean_path.to_string_lossy().into_owned()) else {
            continue;
        };
        entries.push(RemoteDirEntry {
            name,
            path: entry_path,
        });
    }
    entries.sort_by(|a, b| {
        let a_dot = a.name.starts_with('.');
        let b_dot = b.name.starts_with('.');
        a_dot
            .cmp(&b_dot)
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
            .then_with(|| a.name.cmp(&b.name))
    });
    entries.truncate(MAX_REMOTE_DIRS);
    let current = RemotePath::new(canonical.to_string_lossy().into_owned()).map_err(|err| {
        HostRpcError::InvalidRequest {
            message: err.to_string(),
        }
    })?;
    let parent = canonical
        .parent()
        .filter(|p| *p != canonical.as_path())
        .and_then(|p| RemotePath::new(p.to_string_lossy().into_owned()).ok());
    Ok(WorkspaceOpResponse::RemoteDirs {
        current,
        parent,
        entries,
    })
}
