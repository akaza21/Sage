use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sage_acp_core::ChatRuntimeRelease;
use sage_acp_protocol::contract::SageProjectId;
use sage_acp_store::{list_threads, load_thread_members};
use sage_core::error::{AppError, AppResult};
use sage_domain::resource::ResourceRef;
use sage_git::worktrees::{
    RemovedWorktree, Worktree, add_worktree, list_worktrees, refuse_unsaved_work, remove_worktree,
};
use sage_project::conservative_overlap_key;
use sage_ui_model::{RailSessionStatus, project_chat_rail_status};
use sage_workbench_store::{
    CleanupOutcome, CleanupScope, DataCleanupStore as _, EditorBufferStore as _,
    ProjectRegistryStore as _,
};

use super::BackendRuntime;

pub const AGENT_IS_WORKING: &str = "An agent is still working in it. Stop the chat first.";
const CLONE_CANCEL_LIMIT: Duration = Duration::from_secs(5);

#[derive(Default)]
pub(super) struct RunningClones {
    cancels: Mutex<Vec<Arc<AtomicBool>>>,
    ended: Condvar,
}

impl RunningClones {
    fn list(&self) -> MutexGuard<'_, Vec<Arc<AtomicBool>>> {
        let running = self.cancels.lock();
        running.unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone)]
pub struct ProjectWorktree {
    pub worktree: Worktree,
    pub opens: Option<String>,
    pub used_by: Vec<String>,
}

pub struct WorktreeUsers {
    pub projects: Vec<String>,
    pub open_files: Vec<(String, ResourceRef)>,
    pub done_threads: HashSet<String>,
}

impl BackendRuntime {
    pub fn clone_repository(
        &self,
        address: &str,
        parent: &Path,
        cancelled: Arc<AtomicBool>,
        progress: impl Fn(&str) + Send + Sync + 'static,
    ) -> AppResult<PathBuf> {
        let cancel = Arc::clone(&cancelled);
        let clone = sage_git::clone::clone_repository(address, parent, cancelled, progress);
        self.inner.clones.list().push(Arc::clone(&cancel));
        let cloned = self.inner.tokio.block_on(clone);
        let mut running = self.inner.clones.list();
        running.retain(|other| !Arc::ptr_eq(other, &cancel));
        self.inner.clones.ended.notify_all();
        cloned
    }

    pub(super) fn cancel_clones(&self) {
        let running = self.inner.clones.list();
        for cancelled in running.iter() {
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
        let listed = self
            .inner
            .tokio
            .block_on(list_worktrees(&workspace))?
            .worktrees;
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

    pub(super) fn git_writer(&self) -> Arc<()> {
        self.inner.git_writers.clone()
    }

    /// Git actions that write files at this moment, which quitting would stop half way.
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
        self.git_side_work(project_id, root_id, |workspace| async move {
            remove_worktree(&workspace, &path).await
        })
    }

    pub fn unsaved_work_in_worktree(&self, shown: &ProjectWorktree) -> Option<String> {
        let worktree = Some(&shown.worktree).filter(|worktree| !worktree.missing)?;
        let checked = refuse_unsaved_work(&worktree.path);
        let refused = self.inner.tokio.block_on(checked).err()?;
        Some(refused.public_message())
    }

    pub fn remove_empty_folder(&self, folder: &Path) -> RemovedWorktree {
        let removed = sage_git::worktrees::remove_empty_folder(folder);
        self.inner.tokio.block_on(removed)
    }

    pub fn remove_project(&self, project_id: &str) -> AppResult<CleanupOutcome> {
        self.end_idle_agents(project_id)?;
        self.database().clean_up(project_id, CleanupScope::Project)
    }

    fn end_idle_agents(&self, project_id: &str) -> AppResult<()> {
        let project = parse_project(project_id)?;
        let ended = self.inner.acp.release_project_runtimes(&project);
        match self.inner.tokio.block_on(ended) {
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
                let title = &open.title;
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
                let file = &file.relative_path;
                return refuse(format!("“{file}” has text that is not saved."));
            }
            let mut open = users.open_files.iter().filter(|(id, _)| id == project_id);
            if let Some((_, file)) = open.find(|(_, file)| is_inside(file)) {
                let file = &file.relative_path;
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

pub(super) fn folder_key(folder: &Path) -> PathBuf {
    let folder = folder.canonicalize().unwrap_or_else(|_| folder.into());
    conservative_overlap_key(&folder).into()
}
