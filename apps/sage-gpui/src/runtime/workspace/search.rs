//! Bounded multi-root `.gitignore`-aware workspace search and file-listing helpers backed by
//! `sage_workspace::search` and `sage_workspace::path_index`.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use sage_core::error::{AppError, AppResult};
use sage_domain::project::WorkspaceEntry;
use sage_domain::resource::ResourceRef;
use sage_workbench_store::ProjectRegistryStore;
use sage_workspace::Workspace;
use sage_workspace::ignore_rules::global_excludes_path;
use sage_workspace::path_glob::default_files_exclude;
use sage_workspace::path_index::{
    self, IndexInputs,
    query::{Outcome, QuickOpenQuery},
};
use sage_workspace::search::{SearchControl, WorkspaceSearchOptions, search_workspaces};

use super::{BackendRuntime, SearchHit};

const MAX_QUICK_OPEN_FILES: usize = 5_000;
static QUICK_OPEN_GEN: AtomicU64 = AtomicU64::new(1);

impl BackendRuntime {
    /// Editor Search over every project root through `sage_workspace`'s parallel engine:
    /// `(hits, truncated)`, at most `MAX_SEARCH_MATCHES`. `control` streams the live
    /// match count and cancels a superseded search.
    pub fn search_workspace(
        &self,
        project_id: &str,
        query: &str,
        options: &WorkspaceSearchOptions,
        control: &SearchControl,
    ) -> AppResult<(Vec<SearchHit>, bool)> {
        let workspaces = self.project_workspaces(project_id)?;
        search_workspaces(project_id, workspaces, query, options, control)
    }

    /// Lists project files via `sage_workspace::path_index` respecting `.gitignore` and caps.
    pub fn list_workspace_files_bounded(
        &self,
        project_id: &str,
    ) -> AppResult<(Vec<WorkspaceEntry>, bool)> {
        let workspaces = self.project_workspaces(project_id)?;
        let inputs = IndexInputs {
            project_id: project_id.to_owned(),
            roots: workspaces
                .iter()
                .map(|ws| (ws.root_id().to_owned(), ws.root().to_path_buf()))
                .collect(),
            use_ignore_files: true,
            files_exclude: default_files_exclude(),
            global_excludes: global_excludes_path(),
        };
        let generation = QUICK_OPEN_GEN.fetch_add(1, Ordering::Relaxed);
        let query = QuickOpenQuery {
            text: "",
            limit: MAX_QUICK_OPEN_FILES,
            generation,
            session: generation,
            recent: &[],
            browse: true,
        };
        match path_index::query::run(&inputs, &query, path_index::ticket()) {
            Outcome::Ready {
                results,
                files,
                truncated,
                ..
            } => {
                let entries = results
                    .into_iter()
                    .map(|r| {
                        let name = r
                            .relative_path
                            .rsplit('/')
                            .next()
                            .unwrap_or(&r.relative_path)
                            .to_owned();
                        WorkspaceEntry {
                            name,
                            resource: ResourceRef {
                                root_id: r.root_id,
                                relative_path: r.relative_path,
                            },
                            kind: "file".into(),
                            byte_len: None,
                            ignored: false,
                        }
                    })
                    .collect();
                Ok((entries, truncated || files > MAX_QUICK_OPEN_FILES))
            }
            Outcome::Superseded => Ok((Vec::new(), true)),
        }
    }

    fn project_workspaces(&self, project_id: &str) -> AppResult<Vec<Workspace>> {
        let roots = self.inner.database.root_records(project_id)?;
        if roots.is_empty() {
            return Err(AppError::InvalidRequest("project has no roots".into()));
        }
        let mut out = Vec::with_capacity(roots.len());
        for root in roots {
            if let Ok(ws) = Workspace::open(project_id, &root.id, Path::new(&root.absolute_path)) {
                out.push(ws);
            }
        }
        if out.is_empty() {
            return Err(AppError::InvalidRequest(
                "no project roots are accessible".into(),
            ));
        }
        Ok(out)
    }
}
