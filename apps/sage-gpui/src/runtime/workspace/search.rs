//! Bounded multi-root `.gitignore`-aware workspace search and file-listing helpers backed by
//! `sage_workspace::search` and `sage_workspace::path_index`.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use sage_core::error::{AppError, AppResult};
use sage_domain::project::WorkspaceEntry;
use sage_domain::resource::ResourceRef;
use sage_workbench_store::{EditorValue, ProjectRegistryStore};
use sage_workspace::Workspace;
use sage_workspace::ignore_rules::global_excludes_path;
use sage_workspace::path_glob::default_files_exclude;
use sage_workspace::path_index::{
    self, IndexInputs,
    query::{Outcome, QuickOpenQuery},
};
use sage_workspace::search::{
    SearchControl, SearchRules, WorkspaceSearchOptions, WorkspaceSearchOutcome, search_workspaces,
    search_workspaces_detailed,
};

use super::{BackendRuntime, SearchHit};

const MAX_QUICK_OPEN_FILES: usize = 5_000;

#[derive(Default)]
pub struct FileQuery {
    pub text: String,
    pub limit: usize,
    pub generation: Option<u64>,
    pub session: u64,
    pub recent: Vec<ResourceRef>,
}

pub fn next_file_search() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(1);
    LAST.fetch_add(1, Ordering::Relaxed)
}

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
        let options = WorkspaceSearchOptions {
            rules: self.search_rules(project_id)?,
            ..options.clone()
        };
        search_workspaces(&workspaces, query, &options, control)
    }

    pub fn search_workspace_detailed(
        &self,
        project_id: &str,
        query: &str,
        options: &WorkspaceSearchOptions,
        control: &SearchControl,
    ) -> AppResult<WorkspaceSearchOutcome> {
        let workspaces = self.project_workspaces(project_id)?;
        let options = WorkspaceSearchOptions {
            rules: self.search_rules(project_id)?,
            ..options.clone()
        };
        search_workspaces_detailed(&workspaces, query, &options, control)
    }

    pub(super) fn search_rules(&self, project_id: &str) -> AppResult<SearchRules> {
        let settings = self.settings().editor_settings_in(project_id)?;
        Ok(SearchRules {
            use_ignore_files: settings.get("search.useIgnoreFiles")
                != Some(&EditorValue::Bool(false)),
            files_exclude: match settings.get("files.exclude") {
                Some(EditorValue::Globs(patterns)) => patterns.clone(),
                _ => default_files_exclude(),
            },
        })
    }

    /// Lists project files via `sage_workspace::path_index` respecting `.gitignore` and caps.
    pub fn list_workspace_files_bounded(
        &self,
        project_id: &str,
    ) -> AppResult<Option<(Vec<WorkspaceEntry>, bool)>> {
        let query = FileQuery {
            limit: MAX_QUICK_OPEN_FILES,
            session: next_file_search(),
            ..Default::default()
        };
        let (found, more) = match self.find_files(project_id, &query)? {
            Outcome::Ready {
                results,
                files,
                truncated,
                ..
            } => (results, truncated || files > MAX_QUICK_OPEN_FILES),
            Outcome::Superseded => return Ok(None),
        };
        let entries = found.into_iter().map(|file| WorkspaceEntry {
            name: Path::new(&file.relative_path)
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
            resource: ResourceRef {
                root_id: file.root_id,
                relative_path: file.relative_path,
            },
            kind: "file".into(),
            byte_len: None,
            ignored: false,
        });
        Ok(Some((entries.collect(), more)))
    }

    pub fn find_files(&self, project_id: &str, query: &FileQuery) -> AppResult<Outcome> {
        let workspaces = self.project_workspaces(project_id)?;
        let rules = self.search_rules(project_id)?;
        let inputs = IndexInputs {
            project_id: project_id.to_owned(),
            roots: workspaces
                .iter()
                .map(|ws| (ws.root_id().to_owned(), ws.root().to_path_buf()))
                .collect(),
            use_ignore_files: rules.use_ignore_files,
            files_exclude: rules.files_exclude,
            global_excludes: global_excludes_path(),
        };
        let query = QuickOpenQuery {
            text: &query.text,
            limit: query.limit,
            generation: query.generation,
            session: query.session,
            recent: &query.recent,
            browse: true,
        };
        Ok(path_index::query::run(
            &inputs,
            &query,
            path_index::ticket(),
        ))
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
