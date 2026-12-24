use std::collections::HashSet;

use sage_acp_store::{FileEdit, SavedEdit, chat_file_edits, last_edit_of_each_file};
use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;
use sage_git::file_history::files_committed_since;

use super::BackendRuntime;

const MAX_EDITED_FILES: usize = 2000;

impl BackendRuntime {
    pub fn file_edits(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        count: usize,
    ) -> AppResult<Vec<FileEdit>> {
        let ResourceRef {
            root_id,
            relative_path,
        } = resource;
        sage_acp_store::file_edits(self.database(), project_id, root_id, relative_path, count)
            .map_err(|err| AppError::InvalidRequest(format!("file edits: {err}")))
    }

    pub fn chat_edits_git_lacks(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        (chat_id, turn_id): &(String, Option<String>),
        has_uncommitted: bool,
    ) -> AppResult<Vec<SavedEdit>> {
        let (root_id, path) = (&resource.root_id, &resource.relative_path);
        let (database, turn_id) = (self.database(), turn_id.as_deref());
        let edits = chat_file_edits(database, project_id, root_id, path, chat_id, turn_id)
            .map_err(|err| AppError::InvalidRequest(format!("file edits: {err}")))?;
        if let Some(first) = edits.first().filter(|_| has_uncommitted) {
            let workspace = self.workspace_for_root(project_id, root_id)?;
            let on_any_branch = ["HEAD", "--branches"];
            let committed =
                files_committed_since(&workspace, first.edited_at / 1000, &on_any_branch);
            if !self.inner.tokio.block_on(committed)?.contains_key(path) {
                return Ok(Vec::new());
            }
        }
        Ok(edits)
    }

    pub fn uncommitted_agent_edits(
        &self,
        project_id: &str,
        root_id: &str,
        changed: &HashSet<String>,
    ) -> AppResult<Vec<(String, FileEdit)>> {
        let mut edits =
            last_edit_of_each_file(self.database(), project_id, root_id, MAX_EDITED_FILES)
                .map_err(|err| AppError::InvalidRequest(format!("file edits: {err}")))?;
        edits.retain(|(path, _)| changed.contains(path));
        let Some(oldest) = edits.iter().map(|(_, edit)| edit.edited_at).min() else {
            return Ok(edits);
        };
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let committed = files_committed_since(&workspace, oldest / 1000, &[]);
        let committed = self.inner.tokio.block_on(committed)?;
        edits.retain(|(path, edit)| {
            let last_commit = committed.get(path);
            last_commit.is_none_or(|seconds| edit.edited_at > seconds * 1000)
        });
        Ok(edits)
    }
}
