//! Workspace RPC dispatch and `StagePromptAttachment` bounded staging registry.

use std::path::Path;

use sage_host_protocol::id::RemotePath;
use sage_host_protocol::rpc::{
    HostRpcError, WireProjectRootPath, WorkspaceEntryCreateKind, WorkspaceOpRequest,
    WorkspaceOpResponse, WorkspaceSearchHitWire,
};
use sage_workbench_store::ProjectRegistryStore;
use sage_workspace::search::{SearchControl, WorkspaceSearchOptions};

use crate::local_engine::{LocalHostEngine, map_app_error};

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
            } => {
                let saved = self
                    .save_editor_document(&project_id, request)
                    .map_err(map_app_error)?;
                Ok(WorkspaceOpResponse::EditorSave(saved))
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
            WorkspaceOpRequest::Search {
                project_id,
                query,
                case_sensitive,
                regex,
                include_glob,
                exclude_glob,
            } => {
                let options = WorkspaceSearchOptions {
                    case_sensitive,
                    use_regex: regex,
                    include_patterns: include_glob.into_iter().collect(),
                    exclude_patterns: exclude_glob.into_iter().collect(),
                    ..Default::default()
                };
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
                    })
                    .collect();
                Ok(WorkspaceOpResponse::Search { hits, truncated })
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
        }
    }
}
