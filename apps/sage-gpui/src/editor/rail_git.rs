//! Async Source Control (Git) state & command runner for Pure Editor Mode.
//!
//! Supports multi-repo per-root headers & commits, Conflicts / Staged / Unstaged / Untracked
//! groups, single & batch Stage/Unstage/Discard, Branch switcher & creation, Push/Pull/Fetch,
//! and merge/rebase/cherry-pick/revert sequence Continue/Abort.

use std::collections::{HashMap, HashSet};

use gpui::{App, Context, Entity, FocusHandle, Subscription, Task, Window, prelude::*};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;
use sage_git::commit::CONFLICTS_LEFT;
use sage_git::stash::StashList;
use sage_repo_state::RefreshReason;
use sage_workbench_store::EditorValue;

use crate::state::WorkbenchState;

use super::git_rules::{Transport, message_placeholder, push_remote};
use super::rail::{EditorRail, project_and_runtime};
use super::rail_git_agent_marks::AgentMarks;
use super::rail_git_graph::CommitGraph;
use super::rail_git_groups::say_when_work_takes_long;
use super::rail_git_keys::ChangeList;
use super::rail_git_questions::Question;
use super::rail_git_repositories::RepositoryPart;
use super::rail_git_tree::{ScmViewMode, is_root_truncated};
use super::rail_git_worktrees::WorktreesState;
use crate::popover::BoundsCell;
use crate::ui::toast;

pub(super) struct CommitBox {
    pub(super) message: Entity<TextareaState>,
    pub(super) button_bounds: BoundsCell,
    pub(super) more_button_bounds: BoundsCell,
    branch: Option<String>,
    _events: Subscription,
}

pub(super) struct GitWorkMeta {
    pub(super) success_toast: Option<String>,
    pub(super) err_prefix: &'static str,
}

pub(super) struct GitRailState {
    pub(super) graph: Entity<CommitGraph>,
    pub(super) commit_boxes: HashMap<String, CommitBox>,
    pub(super) repositories_open: bool,
    pub(super) changes_open: bool,
    pub(super) open_parts: HashSet<(String, RepositoryPart)>,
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
                rail.git.save_stash(&rail.state, root_id, cx);
            }
        });
        Self {
            graph: cx.new(|cx| CommitGraph::new(rail, state.clone(), cx)),
            commit_boxes: HashMap::new(),
            repositories_open: true,
            changes_open: true,
            open_parts: HashSet::new(),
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
        self.confirm_discard = None;
        self.question = None;
        self.folder_collapse_overrides.clear();
        self.more_menu_root = None;
        self.commit_menu_root = None;
        self.recent_commits_root = None;
        self.stash_lists.clear();
        self.agent_marks = AgentMarks::default();
        self.stash_read = None;
    }

    pub(super) fn sync_inputs_and_clears(
        &mut self,
        state: &Entity<WorkbenchState>,
        roots: &[(String, Option<String>)],
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        for (root_id, branch) in roots {
            let commit_box = self.commit_boxes.entry(root_id.clone()).or_insert_with(|| {
                let typed = state.read(cx).commit_message(root_id);
                let message = cx.new(|cx| {
                    TextareaState::new(window, cx)
                        .auto_grow(1, 7)
                        .default_value(typed)
                        .placeholder(message_placeholder(branch.as_deref()))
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
                        } => rail
                            .git
                            .start_commit(&rail.state, &root_id, None, window, cx),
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
                    branch: branch.clone(),
                }
            });
            if commit_box.branch != *branch {
                commit_box.branch.clone_from(branch);
                let placeholder = message_placeholder(branch.as_deref());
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

    pub(super) fn spawn_git_work(
        &mut self,
        meta: GitWorkMeta,
        work: impl FnOnce() -> Result<(), String> + Send + 'static,
        cx: &mut Context<EditorRail>,
    ) {
        self.spawn_git_work_then(meta, work, |_, (), _| {}, cx);
    }

    pub(super) fn spawn_git_work_then<T: Send + 'static>(
        &mut self,
        meta: GitWorkMeta,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        then: impl FnOnce(&mut EditorRail, T, &mut Context<EditorRail>) + 'static,
        cx: &mut Context<EditorRail>,
    ) {
        self.busy = true;
        self.long_work = Some(say_when_work_takes_long(cx));
        self.git_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update(cx, |rail, cx| {
                rail.git.busy = false;
                rail.git.committing = false;
                rail.git.git_task = None;
                rail.git.long_work = None;
                rail.git.takes_long = false;
                match outcome {
                    Ok(result) => {
                        then(rail, result, cx);
                        rail.state.update(cx, |st, cx| {
                            if let Some(msg) = meta.success_toast {
                                st.push_toast(msg, false);
                            }
                            cx.notify();
                        });
                    }
                    Err(err) => {
                        rail.git.question_opens = rail.git.question.is_some();
                        rail.state.update(cx, |st, cx| {
                            st.push_toast(format!("{}: {err}", meta.err_prefix), true);
                            cx.notify();
                        });
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn refresh_status(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<EditorRail>,
    ) {
        self.confirm_discard = None;
        self.question = None;
        let st = state.read(cx);
        if let Some(pid) = st.active_project.as_ref().map(|p| p.id.clone()) {
            st.refresh_repo_state(&pid, RefreshReason::UserRefresh);
        }
        cx.notify();
    }

    pub(super) fn commit_root(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        message: String,
        then: Option<Transport>,
        stage_all_first: bool,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy || message.is_empty() {
            return;
        }
        let (has_staged, merge_active, stageable_resources, remote, is_smart) = {
            let st = state.read(cx);
            let is_smart = st.is_editor_option_on("git.enableSmartCommit");
            let Some(root) = st.repositories.roots.iter().find(|r| r.root_id == root_id) else {
                return;
            };
            if super::git_rules::has_conflicts(root) {
                return toast(state, CONFLICTS_LEFT, true, cx);
            }
            let staged = super::git_rules::has_staged_changes(root);
            let merge = super::git_rules::can_complete_merge(root);
            let stageable: Vec<ResourceRef> = root
                .changes
                .iter()
                .filter(|change| super::git_rules::is_unstaged(change))
                .map(|c| c.resource.clone())
                .collect();
            (staged, merge, stageable, push_remote(root), is_smart)
        };
        let nothing_picked = !has_staged && !merge_active;
        let stage_all_first =
            stage_all_first || (nothing_picked && is_smart && !stageable_resources.is_empty());
        if nothing_picked && !stage_all_first {
            if !stageable_resources.is_empty() {
                self.ask(root_id, Question::StageAll(then), cx);
            }
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        self.question = None;
        self.confirm_discard = None;
        let is_cut = is_list_cut(state, &root_id, cx);
        let next = then.zip(remote);
        let done_root = root_id.clone();
        let committed = if stage_all_first {
            "Committed all changes"
        } else {
            "Committed staged changes"
        };
        let meta = GitWorkMeta {
            success_toast: Some(committed.into()),
            err_prefix: "Commit failed",
        };
        let committed_message = message.clone();
        self.spawn_git_work_then(
            meta,
            move || {
                let left_out = if stage_all_first && !stageable_resources.is_empty() {
                    let staged = if is_cut {
                        runtime.git_stage_all_to_commit(&pid, &root_id)
                    } else {
                        let action = GitFileMutationAction::Stage;
                        runtime.git_change_files(&pid, &root_id, &stageable_resources, action)
                    };
                    staged.map_err(|err| err.public_message())?
                } else {
                    0
                };
                runtime
                    .git_commit(&pid, &root_id, &message)
                    .map(|_| left_out)
                    .map_err(|err| sage_git::public_error::commit(&err))
            },
            move |rail, left_out, cx| {
                rail.say_left_out(left_out, cx);
                if rail.git.message(&done_root, cx) == committed_message {
                    rail.set_commit_message(&done_root, String::new(), cx);
                }
                let git = &mut rail.git;
                if let Some((transport, remote)) = next {
                    git.remote_transport(&rail.state, done_root, remote, transport, cx);
                }
            },
            cx,
        );
        self.committing = true;
    }

    pub(super) fn message(&self, root_id: &str, cx: &Context<EditorRail>) -> String {
        self.commit_boxes
            .get(root_id)
            .map(|commit_box| commit_box.message.read(cx).value().trim().to_owned())
            .unwrap_or_default()
    }
}

impl EditorRail {
    pub(super) fn say_left_out(&mut self, left_out: usize, cx: &mut Context<Self>) {
        if left_out > 0 {
            let files = if left_out == 1 { "file" } else { "files" };
            let msg = format!("Left out {left_out} {files} behind a folder link.");
            self.state
                .update(cx, |state, _| state.push_toast(msg, false));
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
    let mut roots = state.read(cx).repositories.roots.iter();
    roots.any(|root| root.root_id == root_id && is_root_truncated(root))
}
