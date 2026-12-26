//! Stages, unstages and discards the picked files or all of them.

use sage_core::error::AppResult;
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::FileChange;
use sage_domain::resource::ResourceRef;
use sage_git::commit_graph::{
    GraphCursor, GraphPage, MAX_GRAPH_PAGE, commit_files, commit_graph, commit_graph_with_refs,
    graph_refs,
};

use super::BackendRuntime;

impl BackendRuntime {
    pub fn graph_refs(&self, project_id: &str, root_id: &str) -> AppResult<Vec<u8>> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        self.inner.tokio.block_on(graph_refs(&workspace))
    }

    pub fn commit_graph(
        &self,
        project_id: &str,
        root_id: &str,
        from: Option<GraphCursor>,
    ) -> AppResult<GraphPage> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let page = commit_graph(&workspace, from, MAX_GRAPH_PAGE);
        self.inner.tokio.block_on(page)
    }

    pub fn commit_graph_with_refs(
        &self,
        project_id: &str,
        root_id: &str,
        refs: &[u8],
        count: usize,
    ) -> AppResult<GraphPage> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let page = commit_graph_with_refs(&workspace, refs, count);
        self.inner.tokio.block_on(page)
    }

    pub fn commit_files(
        &self,
        project_id: &str,
        root_id: &str,
        oid: &str,
    ) -> AppResult<(Vec<FileChange>, bool)> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let files = commit_files(&workspace, oid);
        self.inner.tokio.block_on(files)
    }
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
