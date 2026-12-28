//! Reads the worktrees of the shown repositories, and opens, creates and deletes one.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui::{App, AppContext as _, Context, Entity, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use sage_git::worktrees::RemovedWorktree;

use crate::runtime::{AGENT_IS_WORKING, ProjectWorktree, WorktreeUsers};
use crate::ui::toast;

use super::rail::EditorRail;
use super::rail_git::GitRailState;
use super::rail_git_questions::Question;
use super::rail_git_repositories::RepositoryPart;

type Listed = Result<Vec<ProjectWorktree>, String>;

const FAILED_RETRY_BACKOFF: Duration = Duration::from_secs(10);

pub(super) struct WorktreesState {
    lists: HashMap<String, Listed>,
    read: Option<Task<()>>,
    loading_key: Option<(String, u64)>,
    failed_key: Option<((String, u64), Instant)>,
    pub(super) branch: Entity<InputState>,
    pub(super) folder: Entity<InputState>,
    suggested_folder: String,
    _events: [Subscription; 2],
}

impl WorktreesState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<EditorRail>) -> Self {
        let input = |hint: &'static str, window: &mut Window, cx: &mut Context<EditorRail>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let branch = input("New branch name for the worktree", window, cx);
        let folder = input("Folder for the worktree", window, cx);
        let on_event = |rail: &mut EditorRail,
                        changed: &Entity<InputState>,
                        event: &InputEvent,
                        window: &mut Window,
                        cx: &mut Context<EditorRail>| {
            let Some((root_id, Question::CreateWorktree)) = rail.git.question.clone() else {
                return;
            };
            match event {
                InputEvent::Change if *changed == rail.git.worktrees.branch => {
                    let is_remote = rail.state.read(cx).active_host_id().is_remote();
                    rail.git
                        .suggest_worktree_folder(&root_id, is_remote, window, cx);
                }
                InputEvent::PressEnter { .. } => {
                    rail.create_worktree(root_id, cx);
                }
                _ => {}
            }
        };
        Self {
            lists: HashMap::new(),
            read: None,
            loading_key: None,
            failed_key: None,
            _events: [
                cx.subscribe_in(&branch, window, on_event),
                cx.subscribe_in(&folder, window, on_event),
            ],
            branch,
            folder,
            suggested_folder: String::new(),
        }
    }
}

fn last_part(path: &str) -> &str {
    let mut parts = path.rsplit(['/', '\\']);
    parts.find(|part| !part.is_empty()).unwrap_or(path)
}

impl ProjectWorktree {
    pub(super) fn name(&self) -> String {
        if self.worktree.is_main {
            return "Main folder".into();
        }
        let path = &self.worktree.path;
        last_part(&path.to_string_lossy()).to_owned()
    }
}

impl GitRailState {
    pub(super) fn worktrees(&self, root_id: &str) -> &[ProjectWorktree] {
        let list = self.worktrees.lists.get(root_id);
        list.and_then(|list| list.as_deref().ok()).unwrap_or(&[])
    }

    pub(super) fn worktrees_error(&self, root_id: &str) -> Option<&str> {
        let list = self.worktrees.lists.get(root_id)?;
        list.as_ref().err().map(String::as_str)
    }

    pub(super) fn ask_to_create_worktree(
        &mut self,
        root_id: String,
        branch: &str,
        is_remote: bool,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        let form = &mut self.worktrees;
        form.suggested_folder.clear();
        form.folder
            .update(cx, |folder, cx| folder.set_value("", window, cx));
        form.branch.update(cx, |input, cx| {
            input.set_value(branch.to_owned(), window, cx)
        });
        self.suggest_worktree_folder(&root_id, is_remote, window, cx);
        self.repositories_open = true;
        self.ask(root_id, Question::CreateWorktree, cx);
    }

    fn suggest_worktree_folder(
        &mut self,
        root_id: &str,
        is_remote: bool,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        let main = self.worktrees(root_id).first();
        let repository = main.map(|main| main.worktree.path.to_string_lossy());
        let form = &self.worktrees;
        let branch = form
            .branch
            .read(cx)
            .value()
            .trim()
            .replace(['/', '\\'], "-");
        let typed = form.folder.read(cx).value() != form.suggested_folder;
        let home = if is_remote {
            Some(PathBuf::from("~"))
        } else {
            std::env::home_dir()
        };
        let (Some(repository), Some(home), false) = (repository, home, typed) else {
            return;
        };
        let name = format!("{}-{branch}", last_part(&repository).to_lowercase());
        let folder = if is_remote {
            format!("~/worktrees/{name}")
        } else {
            home.join("worktrees")
                .join(name)
                .to_string_lossy()
                .into_owned()
        };
        self.worktrees.suggested_folder = if branch.is_empty() {
            String::new()
        } else {
            folder
        };
        let suggested = self.worktrees.suggested_folder.clone();
        self.worktrees
            .folder
            .update(cx, |folder, cx| folder.set_value(suggested, window, cx));
    }
}

impl EditorRail {
    pub(super) fn load_worktrees(&mut self, cx: &mut Context<Self>) {
        self.load_worktrees_for_key(None, cx);
    }

    pub(super) fn load_worktrees_for_key(
        &mut self,
        key: Option<(String, u64)>,
        cx: &mut Context<Self>,
    ) {
        if let Some(ref k) = key {
            if self.git.worktrees.read.is_some()
                && self.git.worktrees.loading_key.as_ref() == Some(k)
            {
                return;
            }
            if self
                .git
                .worktrees
                .failed_key
                .as_ref()
                .is_some_and(|(failed, at)| failed == k && at.elapsed() < FAILED_RETRY_BACKOFF)
            {
                return;
            }
        } else {
            self.git.worktrees.failed_key = None;
        }
        self.git.worktrees.loading_key = key.clone();
        let state = self.state.read(cx);
        let expected_roots = state
            .repositories
            .roots
            .iter()
            .filter(|r| r.state == "repository")
            .count();
        let open = state.active_project.iter().map(|project| &project.id);
        let projects = open.chain(state.projects.iter().map(|project| &project.id));
        let projects: Vec<String> = projects.cloned().collect();
        self.git.worktrees.read = self.read_repositories(
            move |runtime, project_id, root_id| {
                let list = runtime.git_worktrees(project_id, root_id, &projects);
                Some(list.map_err(|error| error.public_message()))
            },
            move |git, lists| {
                git.worktrees.loading_key = None;
                let all_ok = lists.len() == expected_roots && lists.values().all(Result::is_ok);
                git.worktrees.lists = lists;
                if all_ok {
                    git.worktrees.failed_key = None;
                    git.last_worktrees_key = key;
                } else {
                    git.worktrees.failed_key = key.map(|k| (k, Instant::now()));
                    git.last_worktrees_key = None;
                }
            },
            cx,
        );
        if self.git.worktrees.read.is_none() {
            self.git.worktrees.loading_key = None;
        }
    }

    pub(super) fn create_worktree(&mut self, root_id: String, cx: &mut Context<Self>) {
        let typed = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let branch = typed(&self.git.worktrees.branch);
        let folder = typed(&self.git.worktrees.folder);
        if branch.is_empty() {
            return;
        }
        let (shown_root, created) = (root_id.clone(), PathBuf::from(&folder));
        let host_id = self.state.read(cx).active_host_id();
        self.run_git(
            "Could not create the worktree",
            move |runtime, project_id| {
                runtime
                    .git_add_worktree(project_id, &root_id, &branch, &folder)
                    .map_err(|err| err.public_message())
            },
            move |rail, (), cx| {
                rail.git.question = None;
                let part = (shown_root, RepositoryPart::Worktrees);
                rail.git.open_parts.insert(part);
                rail.load_worktrees(cx);
                let state = &rail.state;
                state.update(cx, |state, cx| {
                    state.offer_new_worktree(host_id, created, cx)
                });
            },
            cx,
        );
    }

    pub(super) fn open_worktree(&mut self, shown: &ProjectWorktree, cx: &mut Context<Self>) {
        self.in_worktree(shown, false, cx);
    }

    pub(super) fn start_thread_in_worktree(
        &mut self,
        shown: &ProjectWorktree,
        cx: &mut Context<Self>,
    ) {
        self.in_worktree(shown, true, cx);
    }

    fn in_worktree(&mut self, shown: &ProjectWorktree, new_thread: bool, cx: &mut Context<Self>) {
        if shown.worktree.missing {
            let words = format!("The folder of “{}” is gone.", shown.name());
            toast(&self.state, words, true, cx);
            return;
        }
        let roots = self.state.update(cx, |state, cx| {
            if let Some(project_id) = &shown.opens {
                state.open_project_folder(project_id, cx);
                if new_thread {
                    state.create_chat_in_project(project_id, cx);
                }
            } else {
                let host_id = state.active_host_id();
                state.open_folder_on(host_id, &shown.worktree.path, new_thread, cx);
            }
            let project = state.active_project.iter();
            let roots = project.flat_map(|project| &project.roots);
            roots.map(|root| root.id.clone()).collect::<Vec<_>>()
        });
        let open = roots.into_iter().map(|id| (id, RepositoryPart::Worktrees));
        self.git.open_parts.extend(open);
    }

    pub(super) fn delete_worktree(
        &mut self,
        root_id: String,
        shown: ProjectWorktree,
        asked: bool,
        cx: &mut Context<Self>,
    ) {
        if self.git.busy {
            return;
        }
        let name = shown.name();
        if let Some(why) = self.window_use_of_worktree(&shown, cx) {
            let words = format!("“{name}” can't be deleted. {why}");
            self.git.question_opens = asked;
            toast(&self.state, words, true, cx);
            cx.notify();
            return;
        }
        let state = self.state.read(cx);
        let host_id = state.active_host_id();
        let files = state.every_editor_tab();
        let files = files.filter_map(|tab| tab.kind.project_resource());
        let users = WorktreeUsers {
            projects: state.projects.iter().map(|p| p.id.clone()).collect(),
            open_files: files.map(|(id, file)| (id.into(), file.clone())).collect(),
            done_threads: state.done_chat_ids.clone(),
        };
        let (root, worktree) = (root_id.clone(), shown.clone());
        self.run_git(
            "The worktree can't be deleted",
            move |runtime, project_id| {
                if asked {
                    let removed = runtime.git_remove_worktree(project_id, &root, &worktree, &users);
                    removed.map(Ok)
                } else {
                    let free = runtime.refuse_worktree_in_use(project_id, &root, &worktree, &users);
                    free.and_then(|()| {
                        runtime.unsaved_work_in_worktree(project_id, &root, &worktree)
                    })
                    .map(Err)
                }
                .map_err(|err| err.public_message())
            },
            move |rail, removed, cx| {
                rail.git.question = None;
                match removed {
                    Err(unsaved) => {
                        let question = Question::DeleteWorktree(shown, unsaved);
                        rail.git.ask(root_id, question, cx);
                    }
                    Ok(removed) => {
                        let folder_stays = removed == RemovedWorktree::FilesStay;
                        rail.state.update(cx, |state, cx| {
                            state.forget_worktree(host_id, &shown, folder_stays, cx);
                        });
                        rail.tell_removed_worktree(root_id, shown.worktree.path, removed, cx);
                    }
                }
                rail.load_worktrees(cx);
            },
            cx,
        );
    }

    fn tell_removed_worktree(
        &mut self,
        root_id: String,
        folder: PathBuf,
        removed: RemovedWorktree,
        cx: &mut Context<Self>,
    ) {
        let shown = folder.display();
        let (words, is_err) = match removed {
            RemovedWorktree::WithFolder => (format!("Deleted {shown}"), false),
            RemovedWorktree::FilesStay => (
                format!("Git no longer lists this worktree, but {shown} has files and stays."),
                true,
            ),
            RemovedWorktree::EmptyFolderStays => {
                return self
                    .git
                    .ask(root_id, Question::DeleteEmptyFolder(folder), cx);
            }
        };
        toast(&self.state, words, is_err, cx);
    }

    pub(super) fn delete_empty_folder(
        &mut self,
        root_id: String,
        folder: PathBuf,
        cx: &mut Context<Self>,
    ) {
        let (empty, root) = (folder.clone(), root_id.clone());
        self.run_git(
            "The folder can't be deleted",
            move |runtime, project_id| {
                let removed = runtime.remove_empty_folder(project_id, &root, &empty);
                removed.map_err(|error| error.public_message())
            },
            move |rail, removed, cx| {
                rail.git.question = None;
                rail.tell_removed_worktree(root_id, folder, removed, cx);
            },
            cx,
        );
    }

    fn window_use_of_worktree(&self, shown: &ProjectWorktree, cx: &App) -> Option<String> {
        let state = self.state.read(cx);
        let uses = |project_id: &String| shown.used_by.contains(project_id);
        if state.active_project.as_ref().is_some_and(|p| uses(&p.id)) {
            return Some("It is open. Open another folder first.".into());
        }
        let projects = state.projects.iter().filter(|project| uses(&project.id));
        let mut chats = projects.flat_map(|project| &project.rail_chats);
        if chats.any(|chat| state.is_chat_busy(&chat.id)) {
            return Some(AGENT_IS_WORKING.into());
        }
        let terminals = self.terminals.read(cx);
        terminals
            .is_in_folder(state.active_host_id(), &shown.worktree.path, &shown.used_by)
            .then(|| "A terminal is open in it. Close it first.".into())
    }
}
