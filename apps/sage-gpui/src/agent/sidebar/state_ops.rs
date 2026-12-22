//! Stateful sidebar controller methods: status refresh, popovers, inline rename,
//! Escape dismissal, and cross-platform folder picking via GPUI's native prompt.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use gpui::{Context, DragMoveEvent, Window};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_store::load_chat_statuses;
use sage_domain::project::AgentRailChat;
use sage_ui_model::{ChatRailStatusViewModel, project_chat_status};
use sage_workbench_store::chat_tab_attached_at;

use super::actions::{create_chat_in_project, select_chat_in_project};
use super::menus::{ChatActionTarget, ChatSubmenu, SidebarPopover};
pub(super) use super::snapshot::SidebarSnapshot;
use super::{AgentSidebar, MAX_RAIL_CHATS};
use crate::popover::{BoundsCell, PopoverDismissRegistry, anchor_from_button_bounds};
use crate::shell::splitter::{SplitterDrag, SplitterKind};
use crate::state::{
    DONE_TRAY_MAX_HEIGHT, DONE_TRAY_MIN_HEIGHT, open_request_attention, prompt_open_project_folder,
};

const MAX_BRANCH_PROBED_PROJECTS: usize = 16;

impl AgentSidebar {
    /// Refreshes sidebar chat statuses, read marks, and pinned apps off the UI thread,
    /// prioritizing the 100-chat budget by `updated_at DESC` across all projects.
    pub(super) fn refresh_chat_statuses(&mut self, cx: &mut Context<Self>) {
        let (runtime, rail_rev, pinned_rev, git_rev, active_pid, probe_pids, grouped_ids) = {
            let s = self.state.read(cx);
            let active_pid = s.active_project.as_ref().map(|p| p.id.clone());
            let mut candidates: Vec<(i64, String, String)> =
                s.projects
                    .iter()
                    .chain(s.unscoped_chats.iter())
                    .flat_map(|project| {
                        project.rail_chats.iter().map(move |c| {
                            (c.updated_at.unwrap_or(0), project.id.clone(), c.id.clone())
                        })
                    })
                    .collect();
            candidates.sort_by_key(|(updated_at, _, _)| Reverse(*updated_at));
            candidates.truncate(MAX_RAIL_CHATS);

            let mut by_project: BTreeMap<String, Vec<SageChatId>> = BTreeMap::new();
            for (_, pid, cid) in candidates {
                if let Ok(parsed) = SageChatId::parse(&cid) {
                    by_project.entry(pid).or_default().push(parsed);
                }
            }
            let show_branches = s.sidebar_inbox_prefs().3;
            let probe_pids: Vec<String> = if show_branches {
                s.projects
                    .iter()
                    .filter(|p| active_pid.as_deref() != Some(p.id.as_str()))
                    .take(MAX_BRANCH_PROBED_PROJECTS)
                    .map(|p| p.id.clone())
                    .collect()
            } else {
                Vec::new()
            };
            (
                s.runtime.clone(),
                s.rail_revision,
                s.pinned_apps_rev,
                s.git_revision,
                active_pid,
                probe_pids,
                by_project,
            )
        };
        if let Some(pid) = &active_pid {
            self.expanded_projects.insert(pid.clone());
        }
        let reload_pinned = self.last_pinned_project_id != active_pid
            || self.last_pinned_apps_rev != pinned_rev
            || self.status_refresh_gen == 0;
        self.last_rail_revision = rail_rev;
        self.last_pinned_apps_rev = pinned_rev;
        self.last_git_revision = git_rev;
        self.last_pinned_project_id = active_pid.clone();
        self.status_refresh_gen = self.status_refresh_gen.wrapping_add(1);
        let refresh_gen = self.status_refresh_gen;

        self.status_refresh_task = Some(cx.spawn(async move |this, cx| {
            let (mut rail_statuses, read_marks, created_at, branches, pinned_apps) = cx
                .background_executor()
                .spawn(async move {
                    let pinned = reload_pinned.then(|| runtime.pinned_apps(active_pid.as_deref()));
                    let mut marks = HashMap::new();
                    if let Ok(loaded) = runtime.settings().chat_read_marks() {
                        marks.extend(
                            loaded
                                .marks
                                .into_iter()
                                .map(|m| (m.chat_id, m.read_through)),
                        );
                    }
                    let mut statuses: HashMap<String, ChatRailStatusViewModel> = HashMap::new();
                    let mut created: HashMap<String, i64> = HashMap::new();
                    for (pid_str, ids) in grouped_ids {
                        for cid in &ids {
                            if let Ok(Some(ts)) =
                                chat_tab_attached_at(runtime.database(), &pid_str, cid.as_str())
                            {
                                created.insert(cid.as_str().to_owned(), ts);
                            }
                        }
                        let Ok(pid) = SageProjectId::parse(&pid_str) else {
                            continue;
                        };
                        if let Ok(loaded) = load_chat_statuses(runtime.database(), pid, ids) {
                            for st in loaded {
                                let view = project_chat_status(st);
                                statuses.insert(view.status.chat_id.as_str().to_owned(), view.rail);
                            }
                        }
                    }
                    let mut probed_branches = HashMap::new();
                    for pid in probe_pids {
                        // Spawn-free: reads `HEAD` only, so every refresh re-reads it.
                        let branch = runtime
                            .repo_state()
                            .project_branch_hint(&pid)
                            .and_then(|hint| hint.label().map(str::to_owned));
                        probed_branches.insert(pid, branch);
                    }
                    (statuses, marks, created, probed_branches, pinned)
                })
                .await;
            let _ = this.update(cx, |sidebar, cx| {
                if sidebar.status_refresh_gen != refresh_gen {
                    return;
                }
                sidebar.status_refresh_task = None;
                let requests = sidebar.state.read(cx).open_requests.list();
                for (cid, vm) in &mut rail_statuses {
                    *vm = vm.with_open_request(open_request_attention(requests, cid));
                }
                let first_load = !sidebar.statuses_loaded || !sidebar.read_marks_loaded;
                if first_load {
                    sidebar.inbox_buckets.clear_pins();
                } else {
                    // S-110: keep hover pins stable during live status changes so rows never jump
                    // under the cursor; only let rows that newly need attention break in.
                    for (cid, vm) in &rail_statuses {
                        let prev = sidebar.rail_statuses.get(cid);
                        let newly_attention = (vm.status
                            == sage_ui_model::RailSessionStatus::Failed
                            || vm.attention.is_some())
                            && !prev.is_some_and(|p| {
                                p.status == sage_ui_model::RailSessionStatus::Failed
                                    || p.attention.is_some()
                            });
                        if newly_attention {
                            sidebar.inbox_buckets.invalidate_chat(cid);
                        }
                    }
                }
                sidebar.statuses_loaded = true;
                sidebar.read_marks_loaded = true;
                sidebar.rail_statuses = rail_statuses;
                sidebar.read_marks = read_marks;
                sidebar.chat_created_at = created_at;
                for (pid, branch) in branches {
                    match branch {
                        Some(branch) => sidebar.project_branches.insert(pid, branch),
                        None => sidebar.project_branches.remove(&pid),
                    };
                }
                if let Some(outcome) = pinned_apps {
                    match outcome {
                        Ok((_, pinned)) => sidebar.pinned_apps = pinned,
                        Err(err) => tracing::warn!(error = %err, "Failed to load pinned web apps"),
                    }
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn close_popover(&mut self, cx: &mut Context<Self>) {
        self.hovered_chat_id = None;
        let _ = self.close_popover_if_open(cx);
    }

    pub(super) fn close_popover_if_open(&mut self, cx: &mut Context<Self>) -> bool {
        self.hovered_pr_chat_id = None;
        let closed = self.open_popover.take().is_some();
        if closed {
            cx.notify();
        }
        closed
    }

    pub(super) fn clear_more_press_deferred(&mut self, cx: &mut Context<Self>) {
        if self.more_press_chat_id.is_none() && self.more_press_project_id.is_none() {
            return;
        }
        let weak = cx.weak_entity();
        cx.defer(move |cx| {
            let _ = weak.update(cx, |sb, cx| {
                if sb.more_press_chat_id.take().is_some()
                    | sb.more_press_project_id.take().is_some()
                {
                    cx.notify();
                }
            });
        });
    }

    pub(super) fn clear_more_press_and_hover(&mut self, cx: &mut Context<Self>) {
        let changed = self.more_press_chat_id.take().is_some()
            | self.more_press_project_id.take().is_some()
            | self.clear_hover_state()
            | self.inbox_buckets.set_hovered(false)
            | (self.open_popover.is_none() && self.inbox_buckets.reset());
        if changed {
            cx.notify();
        }
    }

    pub(super) fn toggle_chat_actions_menu(
        &mut self,
        target: ChatActionTarget,
        bounds: &BoundsCell,
        click_pos: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.more_press_chat_id = None;
        let open = matches!(
            &self.open_popover,
            Some(SidebarPopover::ChatActions { target: cur, .. }) if cur.chat_id == target.chat_id
        );
        let id = format!("sidebar-pop-chat-{}", target.chat_id);
        let next =
            PopoverDismissRegistry::should_open_on_toggle(&id, open, window, cx).then(|| {
                SidebarPopover::ChatActions {
                    target,
                    submenu: ChatSubmenu::None,
                    anchor: anchor_from_button_bounds(bounds, click_pos),
                }
            });
        self.set_popover(next, window, cx);
    }

    pub(super) fn toggle_project_actions_menu(
        &mut self,
        project_id: String,
        project_name: String,
        bounds: &BoundsCell,
        click_pos: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.more_press_project_id = None;
        let open = matches!(
            &self.open_popover,
            Some(SidebarPopover::ProjectActions { project_id: cur, .. }) if cur == &project_id
        );
        let id = format!("sidebar-pop-project-{project_id}");
        let next =
            PopoverDismissRegistry::should_open_on_toggle(&id, open, window, cx).then(|| {
                SidebarPopover::ProjectActions {
                    project_id,
                    project_name,
                    confirm_remove: false,
                    anchor: anchor_from_button_bounds(bounds, click_pos),
                }
            });
        self.set_popover(next, window, cx);
    }

    pub(super) fn set_popover(
        &mut self,
        next: Option<SidebarPopover>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opening = next.is_some();
        self.hovered_pr_chat_id = None;
        self.open_popover = next;
        if opening {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub(super) fn set_confirm_delete_chat(
        &mut self,
        target: Option<(String, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opening = target.is_some();
        self.confirm_delete_chat = target;
        if opening {
            window.focus(&self.focus_handle, cx);
        }
        cx.notify();
    }

    pub(super) fn clear_hover_state(&mut self) -> bool {
        self.hovered_chat_id.take().is_some()
            | self.hovered_pr_chat_id.take().is_some()
            | self.hovered_project_id.take().is_some()
    }

    pub(super) fn clear_transient(&mut self, cx: &mut Context<Self>) {
        let changed = self.open_popover.take().is_some()
            | self.confirm_delete_chat.take().is_some()
            | self.renaming_chat.take().is_some()
            | self.hovered_usage_brand.take().is_some()
            | self.more_press_chat_id.take().is_some()
            | self.more_press_project_id.take().is_some()
            | self.clear_hover_state()
            | self.inbox_buckets.reset();
        if changed {
            cx.notify();
        }
    }

    pub(super) fn dismiss_transient(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = self.open_popover.take().is_some()
            || self.renaming_chat.take().is_some()
            || self.confirm_delete_chat.take().is_some();
        if closed {
            cx.notify();
        }
        closed
    }

    pub(super) fn toggle_done_footer(&mut self, cx: &mut Context<Self>) {
        self.done_expanded = !self.done_expanded;
        cx.notify();
    }

    pub(super) fn start_rename(
        &mut self,
        pid: String,
        cid: String,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_popover = None;
        self.hovered_chat_id = None;
        self.hovered_pr_chat_id = None;
        self.renaming_chat = Some((pid, cid));
        self.rename_input.update(cx, |inp, cx| {
            inp.set_value(title, window, cx);
            inp.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some((pid, cid)) = self.renaming_chat.take() else {
            return;
        };
        let next = self.rename_input.read(cx).value().trim().to_owned();
        if !next.is_empty() {
            self.state.update(cx, |s, cx| {
                match s.runtime.rename_chat(&pid, &cid, &next) {
                    Ok(()) => s.reload_bootstrap(),
                    Err(err) => s.push_toast(format!("Rename failed: {err}"), true),
                }
                cx.notify();
            });
        }
        cx.notify();
    }

    pub(super) fn open_project_folder(&self, cx: &mut Context<Self>) {
        prompt_open_project_folder(self.state.clone(), cx);
    }

    pub(super) fn new_chat_in_project(&self, project_id: Option<String>, cx: &mut Context<Self>) {
        create_chat_in_project(&self.state, project_id, cx);
    }

    pub(super) fn open_chat(&mut self, pid: String, cid: String, cx: &mut Context<Self>) {
        self.open_popover = None;
        self.confirm_delete_chat = None;
        self.renaming_chat = None;
        self.hovered_chat_id = None;
        self.hovered_pr_chat_id = None;
        select_chat_in_project(&self.state, &pid, cid, cx);
        cx.notify();
    }

    pub(super) fn is_unread(&self, chat: &AgentRailChat, active_cid: Option<&str>) -> bool {
        if !self.read_marks_loaded {
            return false;
        }
        let vm = self.rail_statuses.get(&chat.id).copied();
        let read_through = self.read_marks.get(&chat.id).copied().unwrap_or(0);
        super::inbox_projection::is_chat_unread(chat, vm, active_cid, read_through)
    }

    pub(super) fn finish_done_tray_drag(&mut self, cx: &mut Context<Self>) {
        self.dragging_done_tray = false;
        if let Some(height) = self.drag_done_tray_height.take() {
            self.state
                .update(cx, |s, cx| s.set_done_tray_height(height, cx));
        }
        cx.notify();
    }

    pub(super) fn handle_done_tray_drag(
        &mut self,
        event: &DragMoveEvent<SplitterDrag>,
        cx: &mut Context<Self>,
    ) {
        if event.drag(cx).kind != SplitterKind::DoneTray {
            return;
        }
        self.dragging_done_tray = true;
        let bottom_y = f32::from(event.bounds.origin.y + event.bounds.size.height);
        let cur_y = f32::from(event.event.position.y);
        let desired = (bottom_y - cur_y - 68.0)
            .round()
            .clamp(DONE_TRAY_MIN_HEIGHT, DONE_TRAY_MAX_HEIGHT);
        if self
            .drag_done_tray_height
            .is_none_or(|prev| (prev - desired).abs() >= 0.5)
        {
            self.drag_done_tray_height = Some(desired);
            cx.notify();
        }
    }
}
