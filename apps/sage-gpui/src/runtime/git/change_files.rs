//! Stages, unstages and discards the picked files or all of them.

use sage_core::error::AppResult;
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;

use super::BackendRuntime;

impl BackendRuntime {
    pub(super) fn git_batch(
        &self,
        project_id: &str,
        root_id: &str,
        resources: &[ResourceRef],
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        let resources = resources.to_vec();
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::batch::mutate_paths(&ws, &resources, action).await
        })
    }

    pub fn git_change_all(
        &self,
        project_id: &str,
        root_id: &str,
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::batch::mutate_all(&ws, action).await
        })
    }

    pub fn git_stage_all_to_commit(&self, project_id: &str, root_id: &str) -> AppResult<usize> {
        self.git_mutation(project_id, root_id, |ws| async move {
            sage_git::batch::stage_all_to_commit(&ws).await
        })
    }

    pub fn git_change_files(
        &self,
        project_id: &str,
        root_id: &str,
        resources: &[ResourceRef],
        action: GitFileMutationAction,
    ) -> AppResult<usize> {
        match resources {
            [resource] => self
                .git_mutate_file(project_id, resource, action)
                .map(|()| 0),
            _ => self.git_batch(project_id, root_id, resources, action),
        }
    }
}
