//! Reads the worktrees of the shown repositories, and opens, creates and deletes one.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{App, AppContext as _, Context, Entity, Subscription, Task, Window};
use gpui_component::input::{InputEvent, InputState};
use sage_git::worktrees::RemovedWorktree;

use crate::runtime::{AGENT_IS_WORKING, ProjectWorktree, WorktreeUsers};
use crate::state::WorkbenchState;
use crate::ui::toast;

use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::{GitRailState, GitWorkMeta};
use super::rail_git_questions::Question;
use super::rail_git_repositories::RepositoryPart;

type Listed = Result<Vec<ProjectWorktree>, String>;

pub(super) struct WorktreesState {
    lists: HashMap<String, Listed>,
    read: Option<Task<()>>,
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
                    rail.git.suggest_worktree_folder(&root_id, window, cx);
                }
                InputEvent::PressEnter { .. } => {
                    rail.git.create_worktree(&rail.state, root_id, cx);
                }
                _ => {}
            }
        };
        Self {
            lists: HashMap::new(),
            read: None,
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

impl ProjectWorktree {
    pub(super) fn name(&self) -> String {
        if self.worktree.is_main {
            return "Main folder".into();
        }
        let path = &self.worktree.path;
        let name = path.file_name().unwrap_or(path.as_os_str());
        name.to_string_lossy().into_owned()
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

    pub(super) fn load_worktrees(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((project_id, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let state = state.read(cx);
        let roots = state.repositories.roots.iter();
        let roots = roots.filter(|root| root.state == "repository");
        let roots: Vec<String> = roots.map(|root| root.root_id.clone()).collect();
        let projects = state.projects.iter().map(|project| &project.id);
        let projects: Vec<String> = [&project_id].into_iter().chain(projects).cloned().collect();
        let read = cx.background_spawn(async move {
            let lists = roots.into_iter().map(|root_id| {
                let list = runtime.git_worktrees(&project_id, &root_id, &projects);
                (root_id, list.map_err(|error| error.public_message()))
            });
            lists.collect::<HashMap<_, _>>()
        });
        self.worktrees.read = Some(cx.spawn(async move |rail, cx| {
            let lists = read.await;
            let _ = rail.update(cx, |rail, cx| {
                rail.git.worktrees.lists = lists;
                cx.notify();
            });
        }));
    }

    pub(super) fn ask_to_create_worktree(
        &mut self,
        root_id: String,
        branch: &str,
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
        self.suggest_worktree_folder(&root_id, window, cx);
        self.repositories_open = true;
        self.ask(root_id, Question::CreateWorktree, cx);
    }

    fn suggest_worktree_folder(
        &mut self,
        root_id: &str,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        let main = self.worktrees(root_id).first();
        let repository = main.and_then(|main| main.worktree.path.file_name());
        let form = &self.worktrees;
        let branch = form
            .branch
            .read(cx)
            .value()
            .trim()
            .replace(['/', '\\'], "-");
        let typed = form.folder.read(cx).value() != form.suggested_folder;
        let (Some(repository), Some(home), false) = (repository, std::env::home_dir(), typed)
        else {
            return;
        };
        let name = format!("{}-{branch}", repository.to_string_lossy().to_lowercase());
        let folder = home.join("worktrees").join(name);
        self.worktrees.suggested_folder = if branch.is_empty() {
            String::new()
        } else {
            folder.to_string_lossy().into_owned()
        };
        let suggested = self.worktrees.suggested_folder.clone();
        self.worktrees
            .folder
            .update(cx, |folder, cx| folder.set_value(suggested, window, cx));
    }

    pub(super) fn create_worktree(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((pid, runtime)) = project_and_runtime(state, cx).filter(|_| !self.busy) else {
            return;
        };
        let typed = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let branch = typed(&self.worktrees.branch);
        let folder = typed(&self.worktrees.folder);
        if branch.is_empty() {
            return;
        }
        let meta = GitWorkMeta {
            success_toast: None,
            err_prefix: "Create worktree failed",
        };
        let (shown_root, created) = (root_id.clone(), PathBuf::from(&folder));
        self.spawn_git_work_then(
            meta,
            move || {
                runtime
                    .git_add_worktree(&pid, &root_id, &branch, &folder)
                    .map_err(|err| err.public_message())
            },
            move |rail, (), cx| {
                rail.git.question = None;
                rail.git
                    .open_parts
                    .insert((shown_root, RepositoryPart::Worktrees));
                rail.git.load_worktrees(&rail.state, cx);
                let state = &rail.state;
                state.update(cx, |state, cx| state.offer_new_worktree(created, cx));
            },
            cx,
        );
    }
}

impl EditorRail {
    pub(super) fn open_worktree(&mut self, shown: &ProjectWorktree, cx: &mut Context<Self>) {
        self.in_worktree(shown, cx, |_, _, _| {});
    }

    pub(super) fn start_thread_in_worktree(
        &mut self,
        shown: &ProjectWorktree,
        cx: &mut Context<Self>,
    ) {
        self.in_worktree(shown, cx, |state, project_id, cx| {
            state.create_chat_in_project(project_id, cx);
        });
    }

    fn in_worktree(
        &mut self,
        shown: &ProjectWorktree,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut WorkbenchState, &str, &mut Context<WorkbenchState>),
    ) {
        if shown.worktree.missing {
            let words = format!("The folder of “{}” is gone.", shown.name());
            toast(&self.state, words, true, cx);
            return;
        }
        let roots = self.state.update(cx, |state, cx| {
            let project_id = match &shown.opens {
                Some(project_id) => {
                    state.open_project_folder(project_id, cx);
                    Some(project_id.clone())
                }
                None => state.open_new_folder(&shown.worktree.path, cx),
            };
            if let Some(project_id) = project_id {
                then(state, &project_id, cx);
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
        let project = project_and_runtime(&self.state, cx).filter(|_| !self.git.busy);
        let Some((project_id, runtime)) = project else {
            return;
        };
        let name = shown.name();
        if let Some(why) = self.window_use_of_worktree(&shown, cx) {
            let words = format!("“{name}” can't be deleted. {why}");
            self.git.question_opens = asked;
            toast(&self.state, words, true, cx);
            cx.notify();
            return;
        }
        let meta = GitWorkMeta {
            success_toast: None,
            err_prefix: "The worktree can't be deleted",
        };
        let state = self.state.read(cx);
        let files = state.every_editor_tab();
        let files = files.filter_map(|tab| tab.kind.project_resource());
        let users = WorktreeUsers {
            projects: state.projects.iter().map(|p| p.id.clone()).collect(),
            open_files: files.map(|(id, file)| (id.into(), file.clone())).collect(),
            done_threads: state.done_chat_ids.clone(),
        };
        let (root, worktree) = (root_id.clone(), shown.clone());
        self.git.spawn_git_work_then(
            meta,
            move || {
                if asked {
                    let removed =
                        runtime.git_remove_worktree(&project_id, &root, &worktree, &users);
                    removed.map(Ok)
                } else {
                    let free = runtime.refuse_worktree_in_use(&worktree, &users);
                    free.map(|()| Err(runtime.unsaved_work_in_worktree(&worktree)))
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
                        rail.tell_removed_worktree(root_id, shown.worktree.path, removed, cx);
                    }
                }
                rail.git.load_worktrees(&rail.state, cx);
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
        let runtime = self.state.read(cx).runtime.clone();
        let meta = GitWorkMeta {
            success_toast: None,
            err_prefix: "",
        };
        let empty = folder.clone();
        self.git.spawn_git_work_then(
            meta,
            move || Ok(runtime.remove_empty_folder(&empty)),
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
            .is_in_folder(&shown.worktree.path, &shown.used_by)
            .then(|| "A terminal is open in it. Close it first.".into())
    }
}
