//! Async Source Control (Git) state & command runner for Pure Editor Mode.
//!
//! Supports multi-repo per-root headers & commits, Conflicts / Staged / Unstaged / Untracked
//! groups, single & batch Stage/Unstage/Discard, Branch switcher & creation, Push/Pull/Fetch,
//! and merge/rebase/cherry-pick/revert sequence Continue/Abort.

use std::collections::{HashMap, HashSet};

use gpui::{App, Context, Entity, FocusHandle, Subscription, Task, Window, prelude::*};
use gpui_component::ActiveTheme as _;
use gpui_component::input::{InputEvent, InputState, TextareaState};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::RootRepositoryStatus;
use sage_git::commit::CONFLICTS_LEFT;
use sage_git::public_error;
use sage_git::stash::StashList;
use sage_repo_state::RefreshReason;
use sage_workbench_store::EditorValue;

use crate::runtime::BackendRuntime;
use crate::state::WorkbenchState;

use super::git_rules::{
    Transport, can_complete_merge, has_conflicts, has_staged_changes, is_unstaged,
    message_placeholder, push_remote, unfinished_sequence,
};
use super::rail::{EditorRail, project_and_runtime};
use super::rail_git_agent_marks::AgentMarks;
use super::rail_git_commit::{MESSAGE_FONT_PX, MESSAGE_SIDES_PX};
use super::rail_git_graph::CommitGraph;
use super::rail_git_groups::say_when_work_takes_long;
use super::rail_git_keys::ChangeList;
use super::rail_git_questions::Question;
use super::rail_git_repositories::RepositoryPart;
use super::rail_git_tree::{ScmViewMode, is_root_truncated};
use super::rail_git_worktrees::WorktreesState;
use crate::popover::BoundsCell;
use crate::ui::{line_width, toast};

pub(super) const STILL_WORKING: &str = "Git is still working. Try again when it is done.";

const NOT_SENT: &str = "The commit was not pushed, because you opened another project.";

pub(super) struct CommitBox {
    pub(super) message: Entity<TextareaState>,
    pub(super) button_bounds: BoundsCell,
    pub(super) more_button_bounds: BoundsCell,
    placeholder: String,
    _events: Subscription,
}

pub(super) struct GitRailState {
    pub(super) graph: Entity<CommitGraph>,
    pub(super) commit_boxes: HashMap<String, CommitBox>,
    pub(super) repositories_open: bool,
    pub(super) changes_open: bool,
    pub(super) open_parts: HashSet<(String, RepositoryPart)>,
    pub(super) was_visible: bool,
    pub(super) last_stashes_key: Option<(String, u64)>,
    pub(super) loading_stash: Option<(String, u64)>,
    pub(super) failed_stash: Option<((String, u64), std::time::Instant)>,
    pub(super) last_worktrees_key: Option<(String, u64)>,
    pub(super) stash_lists: HashMap<String, StashList>,
    pub(super) agent_marks: AgentMarks,
    pub(super) stash_read: Option<Task<()>>,
    pub(super) worktrees: WorktreesState,
    pub(super) stash_message: Entity<InputState>,
    _stash_enter: Subscription,
    pub(super) filter_open: bool,
    pub(super) filter_input: Entity<InputState>,
    _filter_sub: Subscription,
    pub(super) default_view_mode: Option<EditorValue>,
    pub(super) view_mode_override: Option<ScmViewMode>,
    pub(super) folder_collapse_overrides: HashMap<(String, &'static str, String), bool>,
    pub(super) more_menu_root: Option<String>,
    pub(super) commit_menu_root: Option<String>,
    pub(super) recent_commits_root: Option<String>,
    pub(super) commits_focus: FocusHandle,
    pub(super) focus_before_commits: Option<FocusHandle>,
    pub(super) collapsed_groups: HashSet<(String, &'static str)>,
    pub(super) confirm_discard: Option<String>,
    pub(super) pointed_actions: Option<String>,
    pub(super) question: Option<(String, Question)>,
    pub(super) busy: bool,
    pub(super) committing: bool,
    pub(super) question_opens: bool,
    pub(super) focus: FocusHandle,
    pub(super) question_focus: FocusHandle,
    pub(super) focus_before_question: Option<FocusHandle>,
    pub(super) list: ChangeList,
    refill_messages: Vec<String>,
    pub(super) merge_message_reads: HashMap<String, Task<()>>,
    git_task: Option<Task<()>>,
    pub(super) takes_long: bool,
    long_work: Option<Task<()>>,
}

impl GitRailState {
    pub(super) fn new(
        state: &Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) -> Self {
        let rail = cx.weak_entity();
        let filter_input = cx.new(|cx| InputState::new(window, cx).placeholder("Filter files…"));
        let _filter_sub = cx.subscribe_in(&filter_input, window, |_, _, ev: &InputEvent, _, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify();
            }
        });
        let stash_message = cx
            .new(|cx| InputState::new(window, cx).placeholder("Message for the stash (optional)"));
        let _stash_enter = cx.subscribe(&stash_message, |rail, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && let Some((root_id, Question::Stash)) = rail.git.question.clone()
            {
                rail.save_stash(root_id, cx);
            }
        });
        Self {
            graph: cx.new(|cx| CommitGraph::new(rail, state.clone(), cx)),
            commit_boxes: HashMap::new(),
            repositories_open: true,
            changes_open: true,
            open_parts: HashSet::new(),
            was_visible: false,
            last_stashes_key: None,
            loading_stash: None,
            failed_stash: None,
            last_worktrees_key: None,
            stash_lists: HashMap::new(),
            agent_marks: AgentMarks::default(),
            stash_read: None,
            worktrees: WorktreesState::new(window, cx),
            stash_message,
            _stash_enter,
            filter_open: false,
            filter_input,
            _filter_sub,
            default_view_mode: None,
            view_mode_override: None,
            folder_collapse_overrides: HashMap::new(),
            more_menu_root: None,
            commit_menu_root: None,
            recent_commits_root: None,
            commits_focus: cx.focus_handle(),
            focus_before_commits: None,
            collapsed_groups: HashSet::new(),
            confirm_discard: None,
            pointed_actions: None,
            question: None,
            busy: false,
            committing: false,
            question_opens: false,
            focus: cx.focus_handle(),
            question_focus: cx.focus_handle(),
            focus_before_question: None,
            list: ChangeList::new(cx),
            refill_messages: Vec::new(),
            merge_message_reads: HashMap::new(),
            git_task: None,
            takes_long: false,
            long_work: None,
        }
    }

    pub(super) fn reset_ephemeral(&mut self) {
        self.close_questions();
        self.folder_collapse_overrides.clear();
        self.more_menu_root = None;
        self.commit_menu_root = None;
        self.recent_commits_root = None;
        self.stash_lists.clear();
        self.agent_marks = AgentMarks::default();
        self.stash_read = None;
        self.was_visible = false;
        (self.last_stashes_key, self.loading_stash, self.failed_stash) = (None, None, None);
        self.last_worktrees_key = None;
    }

    pub(super) fn sync_inputs_and_clears(
        &mut self,
        state: &Entity<WorkbenchState>,
        roots: &[(String, Option<String>)],
        view_width: f32,
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        let font = gpui::font(cx.theme().font_family.clone());
        let room = view_width - MESSAGE_SIDES_PX;
        for (root_id, branch) in roots {
            let fits = |hint: &str| line_width(hint, MESSAGE_FONT_PX, &font, window) <= room;
            let placeholder = message_placeholder(branch.as_deref(), fits);
            let commit_box = self.commit_boxes.entry(root_id.clone()).or_insert_with(|| {
                let typed = state.read(cx).commit_message(root_id);
                let message = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(1, 7)
                        .default_value(typed)
                        .placeholder(placeholder.clone())
                });
                let root_id = root_id.clone();
                let on_event = move |rail: &mut EditorRail,
                                     message: &Entity<TextareaState>,
                                     event: &InputEvent,
                                     window: &mut Window,
                                     cx: &mut Context<EditorRail>| {
                    match event {
                        InputEvent::PressEnter {
                            secondary: true, ..
                        } => rail.start_commit(&root_id, None, window, cx),
                        InputEvent::Change => {
                            let text = message.read(cx).value().to_string();
                            rail.state.update(cx, |state, cx| {
                                state.set_commit_message(&root_id, text, cx);
                            });
                        }
                        _ => {}
                    }
                };
                CommitBox {
                    _events: cx.subscribe_in(&message, window, on_event),
                    message,
                    button_bounds: BoundsCell::default(),
                    more_button_bounds: BoundsCell::default(),
                    placeholder: placeholder.clone(),
                }
            });
            if commit_box.placeholder != placeholder {
                commit_box.placeholder.clone_from(&placeholder);
                commit_box.message.update(cx, |message, cx| {
                    message.set_placeholder(placeholder, window, cx)
                });
            }
        }
        self.commit_boxes
            .retain(|id, _| roots.iter().any(|(root_id, _)| root_id == id));
        if self.recent_commits_root.is_none()
            && let Some(before) = self.focus_before_commits.take()
            && self.commits_focus.contains_focused(window, cx)
        {
            window.focus(&before, cx);
        }
        self.focus_new_question(window, cx);
        for root_id in self.refill_messages.drain(..) {
            if let Some(commit_box) = self.commit_boxes.get(&root_id) {
                let text = state.read(cx).commit_message(&root_id);
                commit_box
                    .message
                    .update(cx, |message, cx| message.set_value(text, window, cx));
            }
        }
    }

    pub(super) fn refresh_status(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        self.close_questions();
        (self.last_stashes_key, self.failed_stash) = (None, None);
        self.last_worktrees_key = None;
        let st = state.read(cx);
        if let Some(pid) = st.active_project.as_ref().map(|p| p.id.clone()) {
            st.refresh_repo_state(&pid, RefreshReason::UserRefresh);
        }
        self.graph.update(cx, |graph, cx| {
            if graph.open {
                graph.look_for_news(false, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn message(&self, root_id: &str, cx: &Context<EditorRail>) -> String {
        self.commit_boxes
            .get(root_id)
            .map(|commit_box| commit_box.message.read(cx).value().trim().to_owned())
            .unwrap_or_default()
    }
}

impl EditorRail {
    pub(super) fn run_git<T: Send + 'static>(
        &mut self,
        failed: &'static str,
        work: impl FnOnce(&BackendRuntime, &str) -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> bool {
        let project = project_and_runtime(&self.state, cx).filter(|_| !self.git.busy);
        let Some((project_id, runtime)) = project else {
            return false;
        };
        self.git.busy = true;
        self.git.long_work = Some(say_when_work_takes_long(cx));
        let work = cx.background_spawn(async move { work(&runtime, &project_id) });
        self.git.git_task = Some(cx.spawn(async move |rail, cx| {
            let outcome = work.await;
            let _ = rail.update(cx, |rail, cx| {
                let git = &mut rail.git;
                (git.busy, git.committing, git.takes_long) = (false, false, false);
                (git.git_task, git.long_work) = (None, None);
                match outcome {
                    Ok(result) => {
                        done(rail, result, cx);
                        rail.state.update(cx, |_, cx| cx.notify());
                    }
                    Err(err) => {
                        git.question_opens = git.question.is_some();
                        toast(&rail.state, format!("{failed}: {err}"), true, cx);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
        true
    }

    pub(super) fn say(&self, words: impl Into<String>, cx: &mut Context<Self>) {
        toast(&self.state, words, false, cx);
    }

    pub(super) fn commit_root(
        &mut self,
        root_id: String,
        message: String,
        then: Option<Transport>,
        stage_all_first: bool,
        cx: &mut Context<Self>,
    ) {
        if message.is_empty() || self.git.committing {
            return;
        }
        if self.git.busy {
            return toast(&self.state, STILL_WORKING, true, cx);
        }
        let state = self.state.read(cx);
        let Some(root) = repository(state, &root_id) else {
            return;
        };
        if has_conflicts(root) {
            return toast(&self.state, CONFLICTS_LEFT, true, cx);
        }
        if let Some(sequence) = unfinished_sequence(root) {
            let words = format!(
                "The {} is not finished. Continue or abort it first.",
                sequence.label()
            );
            return toast(&self.state, words, true, cx);
        }
        let stageable = root.changes.iter().filter(|change| is_unstaged(change));
        let stageable: Vec<_> = stageable.map(|change| change.resource.clone()).collect();
        let nothing_picked = !has_staged_changes(root) && !can_complete_merge(root);
        let is_smart = state.is_editor_option_on("git.enableSmartCommit");
        let stage_all_first =
            stage_all_first || (nothing_picked && is_smart && !stageable.is_empty());
        if nothing_picked && !stage_all_first {
            if !stageable.is_empty() {
                self.git.ask(root_id, Question::StageAll(then), cx);
            } else {
                toast(&self.state, "There are no changes to commit.", true, cx);
            }
            return;
        }
        let is_cut = is_root_truncated(root);
        let next = then.zip(push_remote(root));
        let project = state.active_project.as_ref().map(|it| it.id.clone());
        let (done_root, committed_message) = (root_id.clone(), message.clone());
        let started = self.run_git(
            "Commit failed",
            move |runtime, project_id| {
                let left_out = if !stage_all_first || stageable.is_empty() {
                    Ok(0)
                } else if is_cut {
                    runtime.git_stage_all_to_commit(project_id, &root_id)
                } else {
                    let action = GitFileMutationAction::Stage;
                    runtime.git_change_files(project_id, &root_id, &stageable, action)
                };
                let left_out = left_out.map_err(|err| err.public_message())?;
                runtime
                    .git_commit(project_id, &root_id, &message)
                    .map(|_| left_out)
                    .map_err(|err| public_error::commit(&err))
            },
            move |rail, left_out, cx| {
                rail.say_left_out(left_out, cx);
                rail.clear_used_message(&done_root, &committed_message, cx);
                let open = rail.state.read(cx).active_project.as_ref();
                let is_open = open.map(|it| &it.id) == project.as_ref();
                match next {
                    Some((transport, remote)) if is_open => {
                        rail.remote_transport(done_root, remote, transport, cx);
                    }
                    Some(_) => toast(&rail.state, NOT_SENT, true, cx),
                    None => {}
                }
                let what = if stage_all_first { "all" } else { "staged" };
                rail.say(format!("Committed {what} changes"), cx);
            },
            cx,
        );
        if started {
            self.git.close_questions();
            self.git.committing = true;
        }
    }

    pub(super) fn say_left_out(&mut self, left_out: usize, cx: &mut Context<Self>) {
        if left_out > 0 {
            let files = if left_out == 1 { "file" } else { "files" };
            self.say(
                format!(
                    "Left out {left_out} {files}: a submodule, behind a folder link, or a “\\” in the name. Use Git itself for it."
                ),
                cx,
            );
        }
    }

    pub(super) fn clear_used_message(&mut self, root_id: &str, used: &str, cx: &mut Context<Self>) {
        if self.state.read(cx).commit_message(root_id).trim() == used {
            self.set_commit_message(root_id, String::new(), cx);
        }
    }

    pub(super) fn set_commit_message(
        &mut self,
        root_id: &str,
        message: String,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |state, cx| {
            state.set_commit_message(root_id, message, cx);
        });
        self.git.refill_messages.push(root_id.to_owned());
    }
}

pub(super) fn is_list_cut(state: &Entity<WorkbenchState>, root_id: &str, cx: &App) -> bool {
    repository(state.read(cx), root_id).is_some_and(is_root_truncated)
}

pub(super) fn repository<'a>(
    state: &'a WorkbenchState,
    root_id: &str,
) -> Option<&'a RootRepositoryStatus> {
    let mut roots = state.repositories.roots.iter();
    roots.find(|root| root.root_id == root_id)
}
