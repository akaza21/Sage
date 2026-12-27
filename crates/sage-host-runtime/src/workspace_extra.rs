//! Workspace file CRUD, search, quick-open, and replace operations.

use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, MutexGuard, PoisonError};

use sage_core::error::{AppError, AppResult};
use sage_domain::editor::{BufferRebaseRequest, EditorSaveResult};
use sage_domain::file_operations::{GitFileMutationAction, TrashResourceKind};
use sage_domain::project::WorkspaceEntry;
use sage_domain::resource::ResourceRef;
use sage_editor::{DiskReplace, replace_on_disk, version_to_replace};
use sage_workbench_store::{EditorBufferStore as _, EditorValue, ProjectRegistryStore};
use sage_workspace::ignore_rules::global_excludes_path;
use sage_workspace::path_glob::default_files_exclude;
use sage_workspace::path_index::{
    self, IndexInputs,
    query::{Outcome, QuickOpenQuery},
};
use sage_workspace::resource_trash::ResourceTrashMarker;
use sage_workspace::search::replace::{ReplaceSpec, Replacer, ShownMatches};
use sage_workspace::search::{
    SearchControl, SearchRules, WorkspaceSearchOptions, WorkspaceSearchOutcome,
    search_workspaces_detailed,
};
use sage_workspace::{MAX_EDITABLE_BYTES, Workspace};

use crate::local_engine::LocalHostEngine;
use crate::workspace_ops::DbEditorStore;

pub use crate::engine_dto_types::{FileQuery, SearchHit};

const MAX_QUICK_OPEN_FILES: usize = 5_000;
const MAX_UNDO_BYTES: usize = 64 * 1024 * 1024;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct ReplacedFile {
    pub resource: ResourceRef,
    pub fingerprint: String,
    pub count: u64,
    pub kept: Vec<SearchHit>,
    before: String,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub struct ReplaceReport {
    pub replaced: Vec<ReplacedFile>,
    pub skipped: Vec<(ResourceRef, String)>,
    pub cancelled: bool,
}

pub fn next_file_search() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(1);
    LAST.fetch_add(1, Ordering::Relaxed)
}

impl LocalHostEngine {
    pub(crate) fn one_save_or_move(&self) -> MutexGuard<'_, ()> {
        self.inner
            .saves_and_moves
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub fn create_workspace_file(
        &self,
        project_id: &str,
        parent: &ResourceRef,
        basename: &str,
    ) -> AppResult<ResourceRef> {
        let workspace = self.workspace_for_root(project_id, &parent.root_id)?;
        let committed = Arc::new(AtomicBool::new(false));
        let commit = workspace.create_empty_file_observed(parent, basename, committed);
        self.after_workspace_edit(project_id, commit.map(|commit| commit.resource))
    }

    pub fn create_workspace_folder(
        &self,
        project_id: &str,
        parent: &ResourceRef,
        basename: &str,
    ) -> AppResult<ResourceRef> {
        let workspace = self.workspace_for_root(project_id, &parent.root_id)?;
        let committed = Arc::new(AtomicBool::new(false));
        let commit = workspace.create_directory_observed(parent, basename, committed);
        self.after_workspace_edit(project_id, commit.map(|commit| commit.resource))
    }

    pub fn rename_workspace_entry(
        &self,
        project_id: &str,
        source: &ResourceRef,
        basename: &str,
    ) -> AppResult<ResourceRef> {
        let _turn = self.one_save_or_move();
        let workspace = self.workspace_for_root(project_id, &source.root_id)?;
        let renamed = workspace.rename_entry(source, basename).and_then(|target| {
            if let Err(error) = self
                .database()
                .move_unsaved_editor_text(project_id, source, &target)
            {
                let path = &source.relative_path;
                workspace.rename_entry(&target, path.rsplit('/').next().unwrap_or(path))?;
                return Err(error);
            }
            Ok(target)
        });
        self.after_workspace_edit(project_id, renamed)
    }

    pub fn move_workspace_file(
        &self,
        project_id: &str,
        source: &ResourceRef,
        folder: &ResourceRef,
    ) -> AppResult<ResourceRef> {
        let _turn = self.one_save_or_move();
        let workspace = self.workspace_for_root(project_id, &source.root_id)?;
        self.after_workspace_edit(project_id, workspace.move_file(source, folder))
    }

    pub fn copy_workspace_file(
        &self,
        project_id: &str,
        source: &ResourceRef,
        folder: &ResourceRef,
    ) -> AppResult<ResourceRef> {
        let from = self.workspace_for_root(project_id, &source.root_id)?;
        let into = self.workspace_for_root(project_id, &folder.root_id)?;
        self.after_workspace_edit(project_id, from.copy_file(source, &into, folder))
    }

    pub fn check_folder_can_be_trashed(
        &self,
        project_id: &str,
        folder: &ResourceRef,
    ) -> AppResult<()> {
        self.workspace_for_root(project_id, &folder.root_id)?
            .resource_trash_identity(folder, TrashResourceKind::EmptyFolder)
            .map(drop)
    }

    pub fn git_resolve_conflict(
        &self,
        project_id: &str,
        file: &ResourceRef,
        action: GitFileMutationAction,
        confirmed: bool,
    ) -> AppResult<bool> {
        let workspace = self.workspace_for_root(project_id, &file.root_id)?;
        let question = sage_git::conflict::needs_question(&workspace, file, action);
        if self.inner.tokio.block_on(question)? {
            if !confirmed {
                return Ok(false);
            }
            if action != GitFileMutationAction::MarkResolved {
                self.trash_workspace_resource(project_id, file, false)?;
            }
        }
        self.git_mutate_file(project_id, file, action)?;
        Ok(true)
    }

    pub fn trash_workspace_resource(
        &self,
        project_id: &str,
        source: &ResourceRef,
        is_dir: bool,
    ) -> AppResult<()> {
        let workspace = self.workspace_for_root(project_id, &source.root_id)?;
        let kind = if is_dir {
            TrashResourceKind::EmptyFolder
        } else {
            TrashResourceKind::File
        };
        let identity = workspace.resource_trash_identity(source, kind)?;
        let marker = Arc::new(ResourceTrashMarker::default());
        let trashed = workspace.trash_resource_observed(source, kind, identity, marker);
        self.after_workspace_edit(project_id, trashed.map(|_| ()))
    }

    pub fn search_workspace(
        &self,
        project_id: &str,
        query: &str,
        options: &WorkspaceSearchOptions,
        control: &SearchControl,
    ) -> AppResult<(Vec<SearchHit>, bool)> {
        self.search_workspace_detailed(project_id, query, options, control)
            .map(|outcome| (outcome.matches, outcome.truncated))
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

    pub(crate) fn search_rules(&self, project_id: &str) -> AppResult<SearchRules> {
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
        let roots = self.database().root_records(project_id)?;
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

    pub fn replace_in_files(
        &self,
        project_id: &str,
        spec: &ReplaceSpec,
        files: Vec<(ShownMatches, String)>,
        cancel: &AtomicBool,
    ) -> AppResult<ReplaceReport> {
        let replacer = Replacer::new(spec)?;
        let mut report = ReplaceReport::default();
        let mut undo_bytes = 0;
        for (shown, fingerprint) in files {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            let (mut before, mut kept) = (String::new(), Vec::new());
            let written = self.replace_file(project_id, &shown.resource, &fingerprint, |text| {
                if undo_bytes + text.len() > MAX_UNDO_BYTES {
                    return Err(AppError::ResourceLimit(
                        "Undo holds no more text, replace again for the rest".into(),
                    ));
                }
                let replaced = replacer.replace(text, Some(&shown), MAX_EDITABLE_BYTES as usize)?;
                text.clone_into(&mut before);
                kept = replaced.kept;
                Ok((replaced.content, replaced.count))
            });
            match written {
                Ok((fingerprint, count)) => {
                    undo_bytes += before.len();
                    for hit in &mut kept {
                        hit.fingerprint.clone_from(&fingerprint);
                    }
                    report.replaced.push(ReplacedFile {
                        resource: shown.resource,
                        fingerprint,
                        count,
                        kept,
                        before,
                    });
                }
                Err(reason) => report.skipped.push((shown.resource, reason)),
            }
        }
        Ok(self.after_workspace_edit(project_id, report))
    }

    pub fn undo_replace(
        &self,
        project_id: &str,
        files: Vec<ReplacedFile>,
    ) -> Vec<(ReplacedFile, String)> {
        let mut skipped = Vec::new();
        for file in files {
            let restored = self.replace_file(project_id, &file.resource, &file.fingerprint, |_| {
                Ok((file.before.clone(), file.count))
            });
            if let Err(reason) = restored {
                skipped.push((file, reason));
            }
        }
        self.after_workspace_edit(project_id, skipped)
    }

    fn replace_file(
        &self,
        project_id: &str,
        resource: &ResourceRef,
        fingerprint: &str,
        edit: impl FnOnce(&str) -> AppResult<(String, u64)>,
    ) -> Result<(String, u64), String> {
        let _turn = self.one_save_or_move();
        let store = DbEditorStore(self.database());
        let written = self
            .workspace_for_root(project_id, &resource.root_id)
            .and_then(|workspace| replace_on_disk(&store, &workspace, resource, fingerprint, edit));
        match written {
            Ok(DiskReplace::Written { fingerprint, count }) => Ok((fingerprint, count)),
            Ok(DiskReplace::Stale | DiskReplace::NoMatches) => {
                Err("it changed in the meantime".into())
            }
            Ok(DiskReplace::KeptUnsaved { .. }) => {
                Err("the new text could not be checked on disk, open the file to look".into())
            }
            Err(AppError::InvalidRequest(reason) | AppError::ResourceLimit(reason)) => Err(reason),
            Err(error) => Err(error.public_message().trim_end_matches('.').to_owned()),
        }
    }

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
