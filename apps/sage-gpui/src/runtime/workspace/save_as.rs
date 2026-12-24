use std::io::ErrorKind;
use std::path::Path;

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{BufferRebaseRequest, EditorSaveResult};
use sage_domain::resource::ResourceRef;
use sage_editor::version_to_replace;
use sage_workbench_store::ProjectRegistryStore as _;

use crate::runtime::BackendRuntime;

impl BackendRuntime {
    pub fn file_in_project(&self, project_id: &str, path: &Path) -> AppResult<ResourceRef> {
        let path = match (path.canonicalize(), path.parent(), path.file_name()) {
            (Err(err), Some(folder), Some(name)) if err.kind() == ErrorKind::NotFound => {
                folder.canonicalize()?.join(name)
            }
            (found, ..) => found?,
        };
        for root in self.database().root_records(project_id)? {
            let Ok(workspace) = self.workspace_for_root(project_id, &root.id) else {
                continue;
            };
            if let Ok(relative) = path.strip_prefix(workspace.root()) {
                let parts = relative.iter().map(|part| part.to_string_lossy());
                return Ok(ResourceRef {
                    root_id: root.id,
                    relative_path: parts.collect::<Vec<_>>().join("/"),
                });
            }
        }
        Err(AppError::InvalidRequest(
            "choose a place inside the open project".into(),
        ))
    }

    pub fn save_editor_text_as(
        &self,
        project_id: &str,
        mut request: BufferRebaseRequest,
    ) -> AppResult<EditorSaveResult> {
        let file = request.resource.clone();
        let workspace = self.workspace_for_root(project_id, &file.root_id)?;
        request.expected_disk = version_to_replace(&workspace, &file)?;
        let saved = self.rebase_and_save_editor_document(project_id, request);
        if !matches!(&saved, Ok(saved) if saved.outcome != "conflict") {
            self.discard_unsaved_text(project_id, &file)?;
        }
        saved
    }
}
