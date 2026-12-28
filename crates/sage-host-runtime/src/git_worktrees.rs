//! Git worktrees, clones, and project cleanup operations.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sage_acp_core::ChatRuntimeRelease;
use sage_acp_protocol::contract::SageProjectId;
use sage_acp_store::{list_threads, load_thread_members};
use sage_core::error::{AppError, AppResult};
use sage_domain::project::ProjectListItem;
use sage_domain::resource::ResourceRef;
use sage_git::worktrees::{
    RemovedWorktree, add_worktree, list_worktrees, refuse_unsaved_work, remove_worktree,
};
use sage_project::conservative_overlap_key;
use sage_ui_model::{RailSessionStatus, project_chat_rail_status};
use sage_workbench_store::{
    CleanupOutcome, CleanupScope, EditorBufferStore as _, ProjectRegistryStore as _,
};

use crate::local_engine::LocalHostEngine;

pub use crate::engine_dto_types::{ProjectWorktree, WorktreeUsers};

pub const AGENT_IS_WORKING: &str = "An agent is still working in it. Stop the chat first.";
const CLONE_CANCEL_LIMIT: Duration = Duration::from_secs(5);

impl LocalHostEngine {
    pub fn clone_repository(
        &self,
        address: &str,
        parent: &Path,
        cancelled: Arc<AtomicBool>,
        progress: impl Fn(&str) + Send + Sync + 'static,
    ) -> AppResult<PathBuf> {
        self.clone_repository_named(None, address, parent, cancelled, progress)
    }

    pub fn clone_repository_named(
        &self,
        clone_id: Option<String>,
        address: &str,
        parent: &Path,
        cancelled: Arc<AtomicBool>,
        progress: impl Fn(&str) + Send + Sync + 'static,
    ) -> AppResult<PathBuf> {
        let cancel = Arc::clone(&cancelled);
        let clone = sage_git::clone::clone_repository(address, parent, cancelled, progress);
        self.inner
            .clones
            .list()
            .push((clone_id, Arc::clone(&cancel)));
        let cloned = self.block_on_tokio(clone);
        let mut running = self.inner.clones.list();
        running.retain(|(_, other)| !Arc::ptr_eq(other, &cancel));
        self.inner.clones.ended.notify_all();
        cloned
    }

    pub fn cancel_clone_by_id(&self, clone_id: &str) -> bool {
        let running = self.inner.clones.list();
        let mut matched = false;
        for (id, cancelled) in running.iter() {
            if id.as_deref() == Some(clone_id) {
                cancelled.store(true, Ordering::Release);
                matched = true;
            }
        }
        matched
    }

    pub(crate) fn cancel_clones(&self) {
        let running = self.inner.clones.list();
        for (_, cancelled) in running.iter() {
            cancelled.store(true, Ordering::Release);
        }
        let ended = &self.inner.clones.ended;
        let _ = ended.wait_timeout_while(running, CLONE_CANCEL_LIMIT, |list| !list.is_empty());
    }

    pub fn git_worktrees(
        &self,
        project_id: &str,
        root_id: &str,
        known_projects: &[String],
    ) -> AppResult<Vec<ProjectWorktree>> {
        let workspace = self.workspace_for_root(project_id, root_id)?;
        let listed = self.block_on_tokio(list_worktrees(&workspace))?.worktrees;
        let keys: Vec<PathBuf> = listed.iter().map(|w| folder_key(&w.path)).collect();
        let mut worktrees: Vec<_> = listed
            .into_iter()
            .map(|worktree| ProjectWorktree {
                worktree,
                opens: None,
                used_by: Vec::new(),
            })
            .collect();
        for project_id in known_projects {
            for root in self.database().root_records(project_id)? {
                let root = folder_key(&root.absolute_path);
                let holds_root = keys.iter().enumerate().filter(|(_, k)| root.starts_with(k));
                let Some((index, key)) = holds_root.max_by_key(|(_, k)| k.as_os_str().len()) else {
                    continue;
                };
                let worktree = &mut worktrees[index];
                if root == *key {
                    worktree.opens.get_or_insert_with(|| project_id.clone());
                }
                worktree.used_by.push(project_id.clone());
            }
        }
        Ok(worktrees)
    }

    pub(crate) fn worktrees_of_every_project(
        &self,
        project_id: &str,
        root_id: &str,
    ) -> AppResult<Vec<ProjectWorktree>> {
        self.git_worktrees(project_id, root_id, &self.every_project_id()?)
    }

    pub(crate) fn worktree_and_users_now(
        &self,
        project_id: &str,
        root_id: &str,
        mut shown: ProjectWorktree,
        mut users: WorktreeUsers,
    ) -> AppResult<(ProjectWorktree, WorktreeUsers)> {
        let folder = folder_key(&shown.worktree.path);
        let listed = self.worktrees_of_every_project(project_id, root_id)?;
        let now = listed
            .into_iter()
            .find(|now| folder_key(&now.worktree.path) == folder);
        if let Some(now) = now {
            shown.used_by = now.used_by;
        }
        users.projects = self.every_project_id()?;
        Ok((shown, users))
    }

    fn every_project_id(&self) -> AppResult<Vec<String>> {
        let projects = self.database().project_list()?;
        Ok(projects.into_iter().map(|project| project.id).collect())
    }

    pub(crate) fn git_writer(&self) -> Arc<()> {
        self.inner.git_writers.clone()
    }

    pub fn running_git_writers(&self) -> usize {
        Arc::strong_count(&self.inner.git_writers) - 1
    }

    pub fn git_add_worktree(
        &self,
        project_id: &str,
        root_id: &str,
        branch: &str,
        folder: &str,
    ) -> AppResult<()> {
        let (branch, folder) = (branch.to_owned(), folder.to_owned());
        let _writer = self.git_writer();
        self.git_side_work(project_id, root_id, |workspace| async move {
            add_worktree(&workspace, &branch, &folder).await
        })
    }

    pub fn git_remove_worktree(
        &self,
        project_id: &str,
        root_id: &str,
        shown: &ProjectWorktree,
        users: &WorktreeUsers,
    ) -> AppResult<RemovedWorktree> {
        self.refuse_worktree_in_use(shown, users)?;
        for project_id in &shown.used_by {
            self.end_idle_agents(project_id)?;
        }
        let path = shown.worktree.path.clone();
        let _writer = self.git_writer();
        let removed = self.git_side_work(project_id, root_id, |workspace| async move {
            remove_worktree(&workspace, &path).await
        })?;
        if removed != RemovedWorktree::FilesStay {
            for project_id in &shown.used_by {
                if let Err(error) = self.remember_deleted_worktree(project_id) {
                    tracing::warn!(%error, "a deleted worktree could not be remembered");
                }
            }
        }
        Ok(removed)
    }

    fn remember_deleted_worktree(&self, project_id: &str) -> AppResult<()> {
        if self.database().root_records(project_id)?.len() == 1 {
            self.settings().remember_deleted_worktree(project_id)?;
        }
        Ok(())
    }

    pub fn project_list(&self) -> AppResult<Vec<ProjectListItem>> {
        let mut projects = self.database().project_list()?;
        self.mark_deleted_worktrees(&mut projects)?;
        Ok(projects)
    }

    pub(crate) fn mark_deleted_worktrees(&self, projects: &mut [ProjectListItem]) -> AppResult<()> {
        let deleted = self.settings().deleted_worktrees()?;
        for project in projects.iter_mut().filter(|it| deleted.contains(&it.id)) {
            let roots = self.database().root_records(&project.id)?;
            project.worktree_deleted = roots.iter().all(|root| holds_nothing(&root.absolute_path));
            if !project.worktree_deleted {
                self.settings().forget_deleted_worktree(&project.id)?;
            }
        }
        Ok(())
    }

    pub fn unsaved_work_in_worktree(&self, shown: &ProjectWorktree) -> Option<String> {
        let worktree = Some(&shown.worktree).filter(|worktree| !worktree.missing)?;
        let checked = refuse_unsaved_work(&worktree.path);
        let refused = self.block_on_tokio(checked).err()?;
        Some(refused.public_message())
    }

    pub fn remove_empty_folder(&self, folder: &Path) -> RemovedWorktree {
        let removed = sage_git::worktrees::remove_empty_folder(folder);
        self.block_on_tokio(removed)
    }

    pub fn remove_project(&self, project_id: &str) -> AppResult<CleanupOutcome> {
        self.end_idle_agents(project_id)?;
        sage_workbench_store::clean_up(self.database(), project_id, CleanupScope::Project)
    }

    fn end_idle_agents(&self, project_id: &str) -> AppResult<()> {
        let project = parse_project(project_id)?;
        let ended = self.inner.acp.release_project_runtimes(&project);
        match self.block_on_tokio(ended) {
            Ok(()) => Ok(()),
            Err(ChatRuntimeRelease::TurnRunning) => refuse(AGENT_IS_WORKING.into()),
            Err(_) => refuse("The agent of a chat in it did not end yet. Try again.".into()),
        }
    }

    pub fn refuse_worktree_in_use(
        &self,
        shown: &ProjectWorktree,
        users: &WorktreeUsers,
    ) -> AppResult<()> {
        let store = |error: sage_acp_store::StoreError| AppError::InvalidRequest(error.to_string());
        self.refuse_files_in_use(&shown.worktree.path, users)?;
        let folder = folder_key(&shown.worktree.path);
        let mut terminals = self.terminal_streams().open_folders().into_iter();
        if terminals.any(|terminal| folder_key(&terminal).starts_with(&folder)) {
            return refuse("A terminal is open in it. Close it first.".into());
        }
        let threads = list_threads(self.database(), None).map_err(store)?;
        for project_id in &shown.used_by {
            let started = threads
                .iter()
                .filter(|thread| thread.project_id == *project_id && thread.binding_id.is_some());
            let ids: Vec<&str> = started.clone().map(|t| t.thread_id.as_str()).collect();
            let project = parse_project(project_id)?;
            let chats = load_thread_members(self.database(), &project, &ids).map_err(store)?;
            let is_working = chats.iter().any(|chat| {
                let rail = project_chat_rail_status(chat.status.latest_turn.as_ref());
                matches!(
                    rail.status,
                    RailSessionStatus::Working | RailSessionStatus::Waiting
                )
            });
            if is_working {
                return refuse(AGENT_IS_WORKING.into());
            }
            if let Some(open) = started
                .clone()
                .find(|t| !users.done_threads.contains(&t.thread_id))
            {
                let title = open.title.trim();
                let title = title.strip_prefix("Chat:").unwrap_or(title).trim();
                return refuse(format!(
                    "The chat “{title}” works in it. Mark it as done or archive it first."
                ));
            }
        }
        Ok(())
    }

    fn refuse_files_in_use(&self, folder: &Path, users: &WorktreeUsers) -> AppResult<()> {
        let folder = folder_key(folder);
        for project_id in &users.projects {
            let roots = self.database().root_records(project_id)?;
            let is_inside = |file: &ResourceRef| {
                let root = roots.iter().find(|root| root.id == file.root_id);
                root.is_some_and(|root| {
                    let file = root.absolute_path.join(&file.relative_path);
                    folder_key(&file).starts_with(&folder)
                })
            };
            let unsaved = self.database().unsaved_editor_files(project_id)?;
            if let Some(file) = unsaved.iter().find(|file| is_inside(file)) {
                let file = file.shown_path();
                return refuse(format!("“{file}” has text that is not saved."));
            }
            let mut open = users.open_files.iter().filter(|(id, _)| id == project_id);
            if let Some((_, file)) = open.find(|(_, file)| is_inside(file)) {
                let file = file.shown_path();
                return refuse(format!("“{file}” is open in the Editor. Close it first."));
            }
        }
        Ok(())
    }
}

fn parse_project(project_id: &str) -> AppResult<SageProjectId> {
    SageProjectId::parse(project_id).map_err(|error| AppError::InvalidRequest(error.to_string()))
}

fn refuse<T>(why: String) -> AppResult<T> {
    Err(AppError::InvalidRequest(why))
}

fn holds_nothing(folder: &Path) -> bool {
    folder
        .read_dir()
        .map_or(true, |mut files| files.next().is_none())
}

pub(crate) fn folder_key(folder: &Path) -> PathBuf {
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.into());
    conservative_overlap_key(&folder).into()
}
