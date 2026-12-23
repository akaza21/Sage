//! Async branch, remote transport, sequence, and batch-discard operations for `GitRailState`.

use gpui::{Context, Entity, Window};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;

use crate::popover::PopoverDismissRegistry;
use crate::state::WorkbenchState;

use super::git_rules::{ExclusiveSequence, Transport, admit_local_branch_name, is_safe_discard};
use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::{GitRailState, GitWorkMeta};
use super::rail_git_commit::COMMIT_MENU;
use super::rail_git_tree::ScmViewMode;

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

    pub(super) fn toggle_branch_picker(
        &mut self,
        root_id: String,
        window: &Window,
        cx: &mut Context<EditorRail>,
    ) {
        let open = self.branch_picker_root.as_deref() == Some(root_id.as_str());
        let id = format!("scm-branch-{root_id}");
        if !PopoverDismissRegistry::should_open_on_toggle(&id, open, window, cx) {
            self.branch_picker_root = None;
            self.branch_create_mode = false;
            self.branch_confirm_switch = None;
        } else {
            self.branch_picker_root = Some(root_id);
            self.branch_create_mode = false;
            self.branch_confirm_switch = None;
            self.more_menu_root = None;
            self.clear_branch_input_pending = true;
        }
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
            self.branch_picker_root = None;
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
        self.branch_picker_root = None;
        self.branch_confirm_switch = None;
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

    pub(super) fn create_branch(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        let name = self.branch_input.read(cx).value().trim().to_owned();
        if !admit_local_branch_name(&name) {
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        self.branch_picker_root = None;
        self.branch_create_mode = false;
        self.clear_branch_input_pending = true;
        let meta = GitWorkMeta {
            success_toast: Some(format!("Created & switched to {name}")),
            err_prefix: "Create branch failed",
        };
        self.spawn_git_work(
            meta,
            move || {
                runtime
                    .git_create_branch(&pid, &root_id, &name)
                    .map_err(|err| sage_git::public_error::create_branch(&err))
            },
            cx,
        );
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
            |rail, (), _| rail.git.pending_messages.push((done_root, String::new())),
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
            |rail, undone, cx| {
                let typed = rail.git.message(&done_root, cx);
                let message = [undone, typed].join("\n\n").trim().to_owned();
                rail.git.pending_messages.push((done_root, message));
            },
            cx,
        );
    }

    pub(super) fn discard_all_safe_in_root(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        cx: &mut Context<EditorRail>,
    ) {
        let safe: Vec<ResourceRef> = state
            .read(cx)
            .repositories
            .roots
            .iter()
            .find(|r| r.root_id == root_id)
            .map(|r| {
                r.changes
                    .iter()
                    .filter(|c| is_safe_discard(c))
                    .map(|c| c.resource.clone())
                    .collect()
            })
            .unwrap_or_default();
        self.change_files(state, root_id, safe, GitFileMutationAction::Discard, cx);
    }
}
