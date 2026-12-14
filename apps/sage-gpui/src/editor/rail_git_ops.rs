//! Async branch, remote transport, sequence, and batch-discard operations for `GitRailState`.

use gpui::{Context, Entity};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::resource::ResourceRef;

use crate::state::WorkbenchState;

use super::git_rules::{ExclusiveSequence, admit_local_branch_name, is_safe_discard};
use super::rail::{EditorRail, project_and_runtime};
use super::rail_git::{GitRailState, GitWorkMeta};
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
        window: &gpui::Window,
        cx: &mut Context<EditorRail>,
    ) {
        let open = self.branch_picker_root.as_deref() == Some(root_id.as_str());
        let id = format!("scm-branch-{root_id}");
        if !crate::popover::PopoverDismissRegistry::should_open_on_toggle(&id, open, window, cx) {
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
        window: &gpui::Window,
        cx: &mut Context<EditorRail>,
    ) {
        let open = self.more_menu_root.as_deref() == Some(root_id.as_str());
        let id = format!("scm-more-{root_id}");
        if !crate::popover::PopoverDismissRegistry::should_open_on_toggle(&id, open, window, cx) {
            self.more_menu_root = None;
            self.recent_commits_root = None;
        } else {
            self.more_menu_root = Some(root_id);
            self.recent_commits_root = None;
            self.branch_picker_root = None;
        }
        cx.notify();
    }

    pub(super) fn trash_untracked_files(
        &mut self,
        state: &Entity<WorkbenchState>,
        resources: Vec<ResourceRef>,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy || resources.is_empty() {
            return;
        }
        self.confirm_discard = None;
        self.confirm_discard_folder = None;
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let count = resources.len();
        let meta = GitWorkMeta {
            expected_pid: pid.clone(),
            success_toast: Some(format!("Moved {count} files to Trash")),
            err_prefix: "Trash folder failed",
            clear_commit_root: None,
        };
        self.spawn_git_work(
            meta,
            move || {
                for resource in &resources {
                    if let Err(err) = runtime.trash_workspace_resource(&pid, resource, false) {
                        return Err((err.to_string(), runtime.git_status(&pid).ok()));
                    }
                }
                runtime.git_status(&pid).map_err(|e| (e.to_string(), None))
            },
            cx,
        );
    }
    pub(super) fn trash_untracked_file(
        &mut self,
        state: &Entity<WorkbenchState>,
        resource: ResourceRef,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        self.confirm_discard = None;
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let meta = GitWorkMeta {
            expected_pid: pid.clone(),
            success_toast: Some(format!("Moved {} to Trash", resource.relative_path)),
            err_prefix: "Trash failed",
            clear_commit_root: None,
        };
        self.spawn_git_work(
            meta,
            move || {
                if let Err(err) = runtime.trash_workspace_resource(&pid, &resource, false) {
                    return Err((err.to_string(), runtime.git_status(&pid).ok()));
                }
                runtime.git_status(&pid).map_err(|e| (e.to_string(), None))
            },
            cx,
        );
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
            expected_pid: pid.clone(),
            success_toast: Some(format!("Switched to branch {branch}")),
            err_prefix: "Checkout failed",
            clear_commit_root: None,
        };
        self.spawn_git_work(
            meta,
            move || {
                if let Err(err) = runtime.git_checkout_branch(&pid, &root_id, &branch) {
                    return Err((
                        sage_git::public_error::checkout(&err),
                        runtime.git_status(&pid).ok(),
                    ));
                }
                runtime.git_status(&pid).map_err(|e| (e.to_string(), None))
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
            expected_pid: pid.clone(),
            success_toast: Some(format!("Created & switched to {name}")),
            err_prefix: "Create branch failed",
            clear_commit_root: None,
        };
        self.spawn_git_work(
            meta,
            move || {
                if let Err(err) = runtime.git_create_branch(&pid, &root_id, &name) {
                    return Err((
                        sage_git::public_error::create_branch(&err),
                        runtime.git_status(&pid).ok(),
                    ));
                }
                runtime.git_status(&pid).map_err(|e| (e.to_string(), None))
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
            expected_pid: pid.clone(),
            success_toast: Some("Pulled latest changes".into()),
            err_prefix: "Pull failed",
            clear_commit_root: None,
        };
        self.spawn_git_work(
            meta,
            move || {
                if let Err(err) = runtime.git_pull(&pid, &root_id) {
                    return Err((
                        sage_git::public_error::pull(&err),
                        runtime.git_status(&pid).ok(),
                    ));
                }
                runtime.git_status(&pid).map_err(|e| (e.to_string(), None))
            },
            cx,
        );
    }

    pub(super) fn remote_transport(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        remote: String,
        push: bool,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        self.more_menu_root = None;
        let verb = if push { "Pushed to" } else { "Fetched" };
        let meta = GitWorkMeta {
            expected_pid: pid.clone(),
            success_toast: Some(format!("{verb} {remote}")),
            err_prefix: if push { "Push failed" } else { "Fetch failed" },
            clear_commit_root: None,
        };
        self.spawn_git_work(
            meta,
            move || {
                let res = if push {
                    runtime.git_push_remote(&pid, &root_id, &remote)
                } else {
                    runtime.git_fetch_remote(&pid, &root_id, &remote)
                };
                if let Err(err) = res {
                    return Err((
                        sage_git::public_error::remote_transport(&err),
                        runtime.git_status(&pid).ok(),
                    ));
                }
                runtime.git_status(&pid).map_err(|e| (e.to_string(), None))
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
            expected_pid: pid.clone(),
            success_toast: Some(format!("Continued {}", seq.label())),
            err_prefix: "Sequence continue failed",
            clear_commit_root: None,
        };
        self.spawn_git_work(
            meta,
            move || {
                let res = match seq {
                    ExclusiveSequence::Rebase => runtime
                        .git_continue_rebase(&pid, &root_id)
                        .map_err(|e| sage_git::public_error::rebase(&e)),
                    ExclusiveSequence::CherryPick => runtime
                        .git_continue_cherry_pick(&pid, &root_id)
                        .map_err(|e| sage_git::public_error::cherry_pick(&e)),
                    ExclusiveSequence::Revert => runtime
                        .git_continue_revert(&pid, &root_id)
                        .map_err(|e| sage_git::public_error::revert(&e)),
                    ExclusiveSequence::Merge => {
                        return Err(("Use Commit Merge to complete a merge.".into(), None));
                    }
                };
                if let Err(msg) = res {
                    return Err((msg, runtime.git_status(&pid).ok()));
                }
                runtime.git_status(&pid).map_err(|e| (e.to_string(), None))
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
        let meta = GitWorkMeta {
            expected_pid: pid.clone(),
            success_toast: Some(format!("Aborted {}", seq.label())),
            err_prefix: "Abort failed",
            clear_commit_root: None,
        };
        self.spawn_git_work(
            meta,
            move || {
                if let Err(err) = runtime.git_abort_sequence(&pid, &root_id) {
                    return Err((
                        sage_git::public_error::sequence_abort(&err),
                        runtime.git_status(&pid).ok(),
                    ));
                }
                runtime.git_status(&pid).map_err(|e| (e.to_string(), None))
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
        self.git_batch_mutate(state, root_id, safe, GitFileMutationAction::Discard, cx);
    }
}
