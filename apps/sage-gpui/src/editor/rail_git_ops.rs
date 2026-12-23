//! Async branch, remote transport, sequence, and batch-discard operations for `GitRailState`.

use std::path::PathBuf;

use gpui::{Context, Entity, Window};

use crate::popover::PopoverDismissRegistry;
use crate::state::{EditorRailTab, WorkbenchState};

use crate::ui::toast;

use super::git_rules::{ExclusiveSequence, Transport};
use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::{GitRailState, GitWorkMeta};
use super::rail_git_commit::COMMIT_MENU;
use super::rail_git_questions::Question;
use super::rail_git_tree::ScmViewMode;

#[derive(Clone)]
pub(crate) enum BranchAction {
    Switch(String),
    OpenElsewhere(PathBuf),
    Create { name: String, from: Option<String> },
    Delete(String),
}

impl EditorRail {
    pub(super) fn run_branch_action(
        &mut self,
        root_id: String,
        action: BranchAction,
        cx: &mut Context<Self>,
    ) {
        let (git, state) = (&mut self.git, &self.state);
        match action {
            BranchAction::Switch(branch) => git.switch_branch(state, root_id, branch, cx),
            BranchAction::OpenElsewhere(folder) => {
                let words = format!(
                    "This branch is open in {}. Open that folder to work on it.",
                    folder.display()
                );
                toast(state, words, false, cx);
            }
            BranchAction::Create { name, from } => {
                git.create_branch(state, root_id, name, from, cx)
            }
            BranchAction::Delete(name) => git.delete_branch(state, root_id, name, cx),
        }
    }
}

impl GitRailState {
    pub(super) fn toggle_group(
        &mut self,
        root_id: String,
        group: &'static str,
        cx: &mut Context<EditorRail>,
    ) {
        let key = (root_id, group);
        if !self.collapsed_groups.remove(&key) {
            self.collapsed_groups.insert(key);
        }
        cx.notify();
    }

    pub(super) fn toggle_view_mode(&mut self, current: ScmViewMode, cx: &mut Context<EditorRail>) {
        self.view_mode_override = Some(if current == ScmViewMode::Tree {
            ScmViewMode::Flat
        } else {
            ScmViewMode::Tree
        });
        cx.notify();
    }

    pub(super) fn toggle_filter(&mut self, window: &mut Window, cx: &mut Context<EditorRail>) {
        self.filter_open = !self.filter_open;
        self.filter_input.update(cx, |input, cx| {
            if self.filter_open {
                input.focus(window, cx);
            } else {
                input.set_value("", window, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn toggle_folder(
        &mut self,
        root_id: String,
        group: &'static str,
        dir: String,
        currently_collapsed: bool,
        cx: &mut Context<EditorRail>,
    ) {
        self.folder_collapse_overrides
            .insert((root_id, group, dir), !currently_collapsed);
        cx.notify();
    }

    pub(super) fn toggle_more_menu(
        &mut self,
        root_id: String,
        window: &Window,
        cx: &mut Context<EditorRail>,
    ) {
        let open = self.more_menu_root.as_deref() == Some(root_id.as_str());
        let id = format!("scm-more-{root_id}");
        if !PopoverDismissRegistry::should_open_on_toggle(&id, open, window, cx) {
            self.more_menu_root = None;
            self.recent_commits_root = None;
        } else {
            self.more_menu_root = Some(root_id);
            self.commit_menu_root = None;
            self.recent_commits_root = None;
        }
        cx.notify();
    }

    pub(super) fn toggle_commit_menu(
        &mut self,
        root_id: String,
        window: &Window,
        cx: &mut Context<EditorRail>,
    ) {
        let open = self.commit_menu_root.as_ref() == Some(&root_id);
        let opens = PopoverDismissRegistry::should_open_on_toggle(COMMIT_MENU, open, window, cx);
        self.commit_menu_root = opens.then_some(root_id);
        cx.notify();
    }

    pub(super) fn checkout_branch(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        branch: String,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        self.question = None;
        let meta = GitWorkMeta {
            success_toast: Some(format!("Switched to branch {branch}")),
            err_prefix: "Checkout failed",
        };
        self.spawn_git_work(
            meta,
            move || {
                runtime
                    .git_checkout_branch(&pid, &root_id, &branch)
                    .map_err(|err| sage_git::public_error::checkout(&err))
            },
            cx,
        );
    }

    fn create_branch(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        name: String,
        from: Option<String>,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((pid, runtime)) = project_and_runtime(state, cx).filter(|_| !self.busy) else {
            return;
        };
        let meta = GitWorkMeta {
            success_toast: Some(format!("Created & switched to {name}")),
            err_prefix: "Create branch failed",
        };
        self.spawn_git_work(
            meta,
            move || {
                runtime
                    .git_create_branch(&pid, &root_id, &name, from.as_deref())
                    .map_err(|err| sage_git::public_error::create_branch(&err))
            },
            cx,
        );
    }

    fn delete_branch(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        name: String,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((pid, runtime)) = project_and_runtime(state, cx).filter(|_| !self.busy) else {
            return;
        };
        let meta = GitWorkMeta {
            success_toast: Some(format!("Deleted branch {name}")),
            err_prefix: "Delete branch failed",
        };
        self.spawn_git_work(
            meta,
            move || {
                runtime
                    .git_delete_merged_branch(&pid, &root_id, &name)
                    .map_err(|err| err.public_message())
            },
            cx,
        );
    }

    pub(super) fn switch_branch(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        branch: String,
        cx: &mut Context<EditorRail>,
    ) {
        let roots = &state.read(cx).repositories.roots;
        let root = roots.iter().find(|root| root.root_id == root_id);
        if root.is_none_or(|root| root.changes.is_empty() && !root.changes_overflowed) {
            return self.checkout_branch(state, root_id, branch, cx);
        }
        self.repositories_open = true;
        self.question = Some((root_id, Question::Switch(branch)));
        state.update(cx, |state, cx| {
            state.show_editor_side_bar(EditorRailTab::Git, cx);
        });
        cx.notify();
    }

    pub(super) fn pull_root(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        self.more_menu_root = None;
        let meta = GitWorkMeta {
            success_toast: Some("Pulled latest changes".into()),
            err_prefix: "Pull failed",
        };
        self.spawn_git_work(
            meta,
            move || {
                runtime
                    .git_pull(&pid, &root_id)
                    .map_err(|err| sage_git::public_error::pull(&err))
            },
            cx,
        );
    }

    pub(super) fn remote_transport(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        remote: String,
        transport: Transport,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        self.more_menu_root = None;
        let (done, err_prefix) = match transport {
            Transport::Fetch => ("Fetched", "Fetch failed"),
            Transport::Push => ("Pushed to", "Push failed"),
            Transport::Sync => ("Synced with", "Sync failed"),
        };
        let meta = GitWorkMeta {
            success_toast: Some(format!("{done} {remote}")),
            err_prefix,
        };
        self.spawn_git_work(
            meta,
            move || {
                let res = match transport {
                    Transport::Fetch => runtime.git_fetch_remote(&pid, &root_id, &remote),
                    Transport::Push => runtime.git_push_remote(&pid, &root_id, &remote),
                    Transport::Sync => runtime.git_sync_remote(&pid, &root_id, &remote),
                };
                res.map_err(|err| sage_git::public_error::remote_transport(&err))
            },
            cx,
        );
    }

    pub(super) fn continue_sequence(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        seq: ExclusiveSequence,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let meta = GitWorkMeta {
            success_toast: Some(format!("Continued {}", seq.label())),
            err_prefix: "Sequence continue failed",
        };
        self.spawn_git_work(
            meta,
            move || match seq {
                ExclusiveSequence::Rebase => runtime
                    .git_continue_rebase(&pid, &root_id)
                    .map_err(|e| sage_git::public_error::rebase(&e)),
                ExclusiveSequence::CherryPick => runtime
                    .git_continue_cherry_pick(&pid, &root_id)
                    .map_err(|e| sage_git::public_error::cherry_pick(&e)),
                ExclusiveSequence::Revert => runtime
                    .git_continue_revert(&pid, &root_id)
                    .map_err(|e| sage_git::public_error::revert(&e)),
                ExclusiveSequence::Merge => Err("Use Commit Merge to complete a merge.".into()),
            },
            cx,
        );
    }

    pub(super) fn abort_sequence(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        seq: ExclusiveSequence,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        self.question = None;
        let meta = GitWorkMeta {
            success_toast: Some(format!("Aborted {}", seq.label())),
            err_prefix: "Abort failed",
        };
        self.spawn_git_work(
            meta,
            move || {
                runtime
                    .git_abort_sequence(&pid, &root_id)
                    .map_err(|err| sage_git::public_error::sequence_abort(&err))
            },
            cx,
        );
    }

    pub(super) fn amend(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        sha: String,
        cx: &mut Context<EditorRail>,
    ) {
        let message = self.message(&root_id, cx);
        let Some((pid, runtime)) = project_and_runtime(state, cx).filter(|_| !self.busy) else {
            return;
        };
        self.question = None;
        let done_root = root_id.clone();
        let meta = GitWorkMeta {
            success_toast: Some("Amended the last commit".into()),
            err_prefix: "Amend failed",
        };
        self.spawn_git_work_then(
            meta,
            move || {
                let message = (!message.is_empty()).then_some(message.as_str());
                runtime
                    .git_amend(&pid, &root_id, &sha, message)
                    .map_err(|err| sage_git::public_error::commit(&err))
            },
            move |rail, (), cx| rail.set_commit_message(&done_root, String::new(), cx),
            cx,
        );
    }

    pub(super) fn undo_last_commit(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        sha: String,
        cx: &mut Context<EditorRail>,
    ) {
        let Some((pid, runtime)) = project_and_runtime(state, cx).filter(|_| !self.busy) else {
            return;
        };
        self.more_menu_root = None;
        let done_root = root_id.clone();
        let meta = GitWorkMeta {
            success_toast: Some("Undid the last commit. Its changes are staged.".into()),
            err_prefix: "Undo failed",
        };
        self.spawn_git_work_then(
            meta,
            move || {
                runtime
                    .git_undo_last_commit(&pid, &root_id, &sha)
                    .map_err(|err| sage_git::public_error::commit(&err))
            },
            move |rail, undone, cx| {
                let typed = rail.state.read(cx).commit_message(&done_root);
                let message = [undone, typed].join("\n\n").trim().to_owned();
                rail.set_commit_message(&done_root, message, cx);
            },
            cx,
        );
    }
}
