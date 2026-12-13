//! Async Source Control (Git) state & command runner for Pure Editor Mode.
//!
//! Supports multi-repo per-root headers & commits, Conflicts / Staged / Unstaged / Untracked
//! groups, single & batch Stage/Unstage/Discard, Branch switcher & creation, Push/Pull/Fetch,
//! and merge/rebase/cherry-pick/revert sequence Continue/Abort.

use std::collections::{HashMap, HashSet};

use gpui::{AnyElement, Context, Entity, Subscription, Task, Window, prelude::*};
use gpui_component::input::{InputEvent, InputState};
use sage_domain::file_operations::GitFileMutationAction;
use sage_domain::repository::ProjectRepositoryStatus;
use sage_domain::resource::ResourceRef;

use crate::state::WorkbenchState;
use crate::theme::SagePalette;

use super::rail::{EditorRail, project_and_runtime};
use super::rail_git_groups::render_git_rail;

pub(super) fn discard_key(res: &ResourceRef) -> String {
    format!("{}:{}", res.root_id, res.relative_path)
}

pub(super) struct GitWorkMeta {
    pub(super) expected_pid: String,
    pub(super) success_toast: Option<String>,
    pub(super) err_prefix: &'static str,
    pub(super) clear_commit_root: Option<String>,
}

pub(super) struct GitRailState {
    pub(super) commit_inputs: HashMap<String, Entity<InputState>>,
    commit_subs: HashMap<String, Subscription>,
    pub(super) branch_input: Entity<InputState>,
    pub(super) branch_picker_root: Option<String>,
    pub(super) branch_create_mode: bool,
    pub(super) branch_confirm_switch: Option<(String, String)>,
    pub(super) more_menu_root: Option<String>,
    pub(super) recent_commits_root: Option<String>,
    pub(super) collapsed_groups: HashSet<(String, &'static str)>,
    pub(super) confirm_discard: Option<String>,
    pub(super) confirm_discard_all_root: Option<String>,
    pub(super) confirm_smart_commit_root: Option<String>,
    pub(super) busy: bool,
    clear_commit_pending: Vec<String>,
    pub(super) clear_branch_input_pending: bool,
    git_task: Option<Task<()>>,
}

impl GitRailState {
    pub(super) fn new(window: &mut Window, cx: &mut Context<EditorRail>) -> Self {
        let branch_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter or create branch…"));
        Self {
            commit_inputs: HashMap::new(),
            commit_subs: HashMap::new(),
            branch_input,
            branch_picker_root: None,
            branch_create_mode: false,
            branch_confirm_switch: None,
            more_menu_root: None,
            recent_commits_root: None,
            collapsed_groups: HashSet::new(),
            confirm_discard: None,
            confirm_discard_all_root: None,
            confirm_smart_commit_root: None,
            busy: false,
            clear_commit_pending: Vec::new(),
            clear_branch_input_pending: false,
            git_task: None,
        }
    }

    pub(super) fn reset_ephemeral(&mut self) {
        self.confirm_discard = None;
        self.confirm_discard_all_root = None;
        self.confirm_smart_commit_root = None;
        self.branch_picker_root = None;
        self.branch_create_mode = false;
        self.branch_confirm_switch = None;
        self.more_menu_root = None;
        self.recent_commits_root = None;
    }

    pub(super) fn sync_inputs_and_clears(
        &mut self,
        root_ids: &[String],
        window: &mut Window,
        cx: &mut Context<EditorRail>,
    ) {
        for rid in root_ids {
            if !self.commit_inputs.contains_key(rid) {
                let inp = cx.new(|cx| InputState::new(window, cx).placeholder("Commit message…"));
                let rid_clone = rid.clone();
                let sub = cx.subscribe_in(&inp, window, move |this, _, ev: &InputEvent, _, cx| {
                    if matches!(ev, InputEvent::PressEnter { .. }) {
                        this.git
                            .commit_root(&this.state, rid_clone.clone(), false, cx);
                    }
                });
                self.commit_inputs.insert(rid.clone(), inp);
                self.commit_subs.insert(rid.clone(), sub);
            }
        }
        self.commit_inputs.retain(|id, _| root_ids.contains(id));
        self.commit_subs.retain(|id, _| root_ids.contains(id));
        for rid in self.clear_commit_pending.drain(..) {
            if let Some(inp) = self.commit_inputs.get(&rid) {
                inp.update(cx, |i, cx| i.set_value("", window, cx));
            }
        }
        if self.clear_branch_input_pending {
            self.clear_branch_input_pending = false;
            self.branch_input
                .update(cx, |i, cx| i.set_value("", window, cx));
        }
    }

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

    pub(super) fn toggle_branch_picker(&mut self, root_id: String, cx: &mut Context<EditorRail>) {
        if self.branch_picker_root.as_deref() == Some(root_id.as_str()) {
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

    pub(super) fn toggle_more_menu(&mut self, root_id: String, cx: &mut Context<EditorRail>) {
        if self.more_menu_root.as_deref() == Some(root_id.as_str()) {
            self.more_menu_root = None;
            self.recent_commits_root = None;
        } else {
            self.more_menu_root = Some(root_id);
            self.recent_commits_root = None;
            self.branch_picker_root = None;
        }
        cx.notify();
    }

    pub(super) fn spawn_git_work(
        &mut self,
        meta: GitWorkMeta,
        work: impl FnOnce()
            -> Result<ProjectRepositoryStatus, (String, Option<ProjectRepositoryStatus>)>
        + Send
        + 'static,
        cx: &mut Context<EditorRail>,
    ) {
        self.busy = true;
        self.git_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx.background_executor().spawn(async move { work() }).await;
            let _ = this.update(cx, |rail, cx| {
                rail.git.busy = false;
                rail.git.git_task = None;
                match outcome {
                    Ok(status) => {
                        if let Some(rid) = meta.clear_commit_root {
                            rail.git.clear_commit_pending.push(rid);
                        }
                        rail.state.update(cx, |st, cx| {
                            if st
                                .active_project
                                .as_ref()
                                .is_some_and(|p| p.id == meta.expected_pid)
                            {
                                st.repositories = status;
                                st.git_revision = st.git_revision.wrapping_add(1);
                            }
                            if let Some(msg) = meta.success_toast {
                                st.push_toast(msg, false);
                            }
                            cx.notify();
                        });
                    }
                    Err((err, maybe_status)) => rail.state.update(cx, |st, cx| {
                        if let Some(status) = maybe_status
                            && st
                                .active_project
                                .as_ref()
                                .is_some_and(|p| p.id == meta.expected_pid)
                        {
                            st.repositories = status;
                            st.git_revision = st.git_revision.wrapping_add(1);
                        }
                        st.push_toast(format!("{}: {err}", meta.err_prefix), true);
                        cx.notify();
                    }),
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
        self.confirm_discard_all_root = None;
        self.confirm_smart_commit_root = None;
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let meta = GitWorkMeta {
            expected_pid: pid.clone(),
            success_toast: None,
            err_prefix: "Git status failed",
            clear_commit_root: None,
        };
        self.spawn_git_work(
            meta,
            move || runtime.git_status(&pid).map_err(|e| (e.to_string(), None)),
            cx,
        );
    }

    pub(super) fn commit_root(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        stage_all_first: bool,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy {
            return;
        }
        let message = self
            .commit_inputs
            .get(&root_id)
            .map(|inp| inp.read(cx).value().trim().to_owned())
            .unwrap_or_default();
        if message.is_empty() {
            return;
        }
        let (has_staged, merge_active, stageable_resources) = {
            let st = state.read(cx);
            let Some(root) = st.repositories.roots.iter().find(|r| r.root_id == root_id) else {
                return;
            };
            let staged = super::git_rules::has_staged_changes(root);
            let merge = super::git_rules::can_complete_merge(root);
            let stageable: Vec<ResourceRef> = root
                .changes
                .iter()
                .filter(|c| {
                    !super::git_rules::is_conflicted(c)
                        && crate::state::git_status_is_unstaged(&c.worktree_status)
                })
                .map(|c| c.resource.clone())
                .collect();
            (staged, merge, stageable)
        };
        if !has_staged && !merge_active && !stage_all_first {
            if !stageable_resources.is_empty() {
                self.confirm_smart_commit_root = Some(root_id);
                cx.notify();
            }
            return;
        }
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        self.confirm_smart_commit_root = None;
        self.confirm_discard = None;
        let meta = GitWorkMeta {
            expected_pid: pid.clone(),
            success_toast: Some("Committed staged changes".into()),
            err_prefix: "Commit failed",
            clear_commit_root: Some(root_id.clone()),
        };
        self.spawn_git_work(
            meta,
            move || {
                if stage_all_first
                    && !stageable_resources.is_empty()
                    && let Err(err) = runtime.git_stage_paths(&pid, &root_id, &stageable_resources)
                {
                    return Err((err.to_string(), runtime.git_status(&pid).ok()));
                }
                if let Err(err) = runtime.git_commit(&pid, &root_id, &message) {
                    return Err((
                        sage_git::public_error::commit(&err),
                        runtime.git_status(&pid).ok(),
                    ));
                }
                runtime.git_status(&pid).map_err(|e| (e.to_string(), None))
            },
            cx,
        );
    }

    pub(super) fn git_mutate(
        &mut self,
        state: &Entity<WorkbenchState>,
        resource: ResourceRef,
        action: GitFileMutationAction,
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
            success_toast: None,
            err_prefix: "Git action failed",
            clear_commit_root: None,
        };
        self.spawn_git_work(
            meta,
            move || {
                if let Err(err) = runtime.git_mutate_file(&pid, &resource, action) {
                    return Err((err.to_string(), runtime.git_status(&pid).ok()));
                }
                runtime.git_status(&pid).map_err(|e| (e.to_string(), None))
            },
            cx,
        );
    }

    pub(super) fn git_batch_mutate(
        &mut self,
        state: &Entity<WorkbenchState>,
        root_id: String,
        resources: Vec<ResourceRef>,
        action: GitFileMutationAction,
        cx: &mut Context<EditorRail>,
    ) {
        if self.busy || resources.is_empty() {
            return;
        }
        self.confirm_discard = None;
        self.confirm_discard_all_root = None;
        let Some((pid, runtime)) = project_and_runtime(state, cx) else {
            return;
        };
        let meta = GitWorkMeta {
            expected_pid: pid.clone(),
            success_toast: None,
            err_prefix: "Git batch action failed",
            clear_commit_root: None,
        };
        self.spawn_git_work(
            meta,
            move || {
                let res = match action {
                    GitFileMutationAction::Stage => {
                        runtime.git_stage_paths(&pid, &root_id, &resources)
                    }
                    GitFileMutationAction::Unstage => {
                        runtime.git_unstage_paths(&pid, &root_id, &resources)
                    }
                    GitFileMutationAction::Discard => {
                        runtime.git_discard_paths(&pid, &root_id, &resources)
                    }
                    _ => return Err(("Unsupported batch action".into(), None)),
                };
                if let Err(err) = res {
                    return Err((err.to_string(), runtime.git_status(&pid).ok()));
                }
                runtime.git_status(&pid).map_err(|e| (e.to_string(), None))
            },
            cx,
        );
    }

    pub(super) fn render(
        &self,
        rail: &EditorRail,
        palette: SagePalette,
        cx: &mut Context<EditorRail>,
    ) -> AnyElement {
        render_git_rail(self, rail, palette, cx)
    }
}
