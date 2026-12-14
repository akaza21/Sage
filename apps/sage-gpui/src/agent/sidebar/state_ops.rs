//! Stateful sidebar controller methods: status refresh, popovers, inline rename,
//! Escape dismissal, and cross-platform folder picking via GPUI's native prompt.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

use gpui::{Context, DragMoveEvent, Window};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_acp_service::ProviderUsageSummaryDto;
use sage_acp_store::load_chat_statuses;
use sage_domain::chat::AgentChatSplit;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_domain::project::{AgentRailChat, ProjectListItem};
use sage_ui_model::{ChatRailStatusViewModel, project_chat_status};
use sage_workbench_store::{ChatPullRequest, SidebarEnrichment, chat_tab_attached_at};

use super::actions::{create_chat_in_project, select_chat_in_project};
use super::menus::SidebarPopover;
use super::{AgentSidebar, MAX_RAIL_CHATS};
use crate::shell::splitter::{SplitterDrag, SplitterKind};
use crate::state::{
    DONE_TRAY_MAX_HEIGHT, DONE_TRAY_MIN_HEIGHT, SidebarRailTab, SidebarSortBy, WorkbenchState,
    prompt_open_project_folder,
};
use crate::theme::SagePalette;

const MAX_BRANCH_PROBED_PROJECTS: usize = 16;

pub(super) struct SidebarSnapshot {
    pub(super) palette: SagePalette,
    pub(super) collapsed: bool,
    pub(super) sidebar_width: f32,
    pub(super) rail_tab: SidebarRailTab,
    pub(super) sort_by: SidebarSortBy,
    pub(super) show_timestamps: bool,
    pub(super) show_badges: bool,
    pub(super) enrichment: SidebarEnrichment,
    pub(super) inbox_prefs: (&'static str, &'static str, &'static str, bool),
    pub(super) device_name: String,
    pub(super) done_tray_height: f32,
    pub(super) projects: Vec<ProjectListItem>,
    pub(super) unscoped_chats: Vec<ProjectListItem>,
    pub(super) harnesses: Vec<HarnessDefinition>,
    pub(super) chat_brands: HashMap<String, HarnessBrand>,
    pub(super) chat_diff_stats: HashMap<String, (u64, u64)>,
    pub(super) active_project_branch: Option<(String, String)>,
    pub(super) provider_usage: Option<ProviderUsageSummaryDto>,
    pub(super) pull_requests: HashMap<String, Vec<ChatPullRequest>>,
    pub(super) active_cid: Option<String>,
    pub(super) split_pair: Option<AgentChatSplit>,
    pub(super) done_ids: HashSet<String>,
    pub(super) has_overlay: bool,
}

impl SidebarSnapshot {
    pub(super) fn capture(state: &WorkbenchState) -> Self {
        let flat_changes = state.flattened_repo_changes();
        let brand_for_harness = |hid: &str| {
            state
                .harnesses
                .iter()
                .find(|h| h.id == hid || h.binding_id.as_deref() == Some(hid))
                .and_then(|h| h.brand)
        };
        let mut chat_brands: HashMap<String, HarnessBrand> = state
            .chat_pages
            .iter()
            .filter_map(|(cid, loaded)| {
                let bid = loaded.page.sessions.as_slice().last()?.binding_id.as_str();
                Some((cid.clone(), brand_for_harness(bid)?))
            })
            .collect();
        for (cid, sel) in &state.chat_selections {
            if !chat_brands.contains_key(cid)
                && let Some(hid) = sel.harness_id.as_deref()
                && let Some(brand) = brand_for_harness(hid)
            {
                chat_brands.insert(cid.clone(), brand);
            }
        }
        if let Some(active_cid) = state.active_chat_id.as_deref()
            && !chat_brands.contains_key(active_cid)
            && let Some(brand) = state.harness_for_chat(active_cid).and_then(|h| h.brand)
        {
            chat_brands.insert(active_cid.to_owned(), brand);
        }
        Self {
            palette: state.palette(),
            collapsed: state.sidebar_collapsed,
            sidebar_width: state.agent_sidebar_width,
            rail_tab: state.sidebar_rail_tab,
            sort_by: state.sidebar_sort_by,
            show_timestamps: state.sidebar_show_timestamps,
            show_badges: state.sidebar_show_badges,
            enrichment: state.sidebar_enrichment,
            inbox_prefs: state.sidebar_inbox_prefs(),
            device_name: state.local_device_name().to_owned(),
            done_tray_height: state.done_tray_height,
            projects: state.projects.clone(),
            unscoped_chats: state.unscoped_chats.clone(),
            harnesses: state.harnesses.clone(),
            chat_brands,
            chat_diff_stats: state
                .chat_pages
                .iter()
                .filter_map(|(cid, loaded)| {
                    let pid = loaded.view.project_id.as_str();
                    let files = crate::state::chat_edited_files(pid, loaded, false, &flat_changes);
                    let add: u64 = files.iter().filter_map(|f| f.additions).sum();
                    let del: u64 = files.iter().filter_map(|f| f.deletions).sum();
                    (add > 0 || del > 0).then(|| (cid.clone(), (add, del)))
                })
                .collect(),
            active_project_branch: state.active_project.as_ref().and_then(|proj| {
                let branch =
                    state.repositories.roots.iter().find_map(|r| {
                        r.branch.as_deref().map(str::trim).filter(|b| !b.is_empty())
                    })?;
                Some((proj.id.clone(), branch.to_owned()))
            }),
            provider_usage: state.provider_usage.clone(),
            pull_requests: state.chat_pull_requests.clone(),
            active_cid: state.active_chat_id.clone(),
            split_pair: state.split_chats.clone(),
            done_ids: state.done_chat_ids.clone(),
            has_overlay: state.overlay.is_some(),
        }
    }
}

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
                    .filter(|p| {
                        active_pid.as_deref() != Some(p.id.as_str())
                            && !self.project_branches.contains_key(&p.id)
                    })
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
            let (rail_statuses, read_marks, created_at, branches, pinned_apps) = cx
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
                        if let Ok(status) = runtime.git_status(&pid)
                            && let Some(br) = status.roots.into_iter().find_map(|r| {
                                r.branch
                                    .map(|b| b.trim().to_owned())
                                    .filter(|b| !b.is_empty())
                            })
                        {
                            probed_branches.insert(pid, br);
                        }
                    }
                    (statuses, marks, created, probed_branches, pinned)
                })
                .await;
            let _ = this.update(cx, |sidebar, cx| {
                if sidebar.status_refresh_gen != refresh_gen {
                    return;
                }
                sidebar.status_refresh_task = None;
                sidebar.rail_statuses = rail_statuses;
                sidebar.read_marks = read_marks;
                sidebar.chat_created_at = created_at;
                sidebar.project_branches.extend(branches);
                if let Some(pinned) = pinned_apps {
                    sidebar.pinned_apps = pinned;
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn close_popover(&mut self, cx: &mut Context<Self>) {
        self.hovered_chat_id = None;
        self.hovered_pr_chat_id = None;
        if self.open_popover.take().is_some() {
            cx.notify();
        }
    }

    pub(super) fn set_popover(
        &mut self,
        next: Option<SidebarPopover>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let opening = next.is_some();
        self.hovered_chat_id = None;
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
            | self.clear_hover_state()
            | self.inbox_buckets.reset();
        if changed {
            cx.notify();
        }
    }

    pub(super) fn dismiss_transient(&mut self, cx: &mut Context<Self>) -> bool {
        if self.open_popover.take().is_some() {
            cx.notify();
            return true;
        }
        if self.renaming_chat.take().is_some() {
            cx.notify();
            return true;
        }
        if self.confirm_delete_chat.take().is_some() {
            cx.notify();
            return true;
        }
        false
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
