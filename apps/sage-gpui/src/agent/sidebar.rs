//! Finalized Agent Mode Left Sidebar:
//! `48px` Icon Rail (with 3 individual ungrouped split-arc dual-limit provider rings)
//! + Urgency-ordered Inbox (`Needs input` -> `Ready to review` -> `Working`)
//! + Separate bottom-pinned drag-resizable `Done` tray (closed by default).

mod actions;
mod archived;
mod chat_menu;
mod footer;
mod header;
mod hover_popover;
mod list;
mod menus;
mod project_menu;
mod rail;
mod row_actions;
mod rows;
mod state_ops;
mod usage_popover;

use std::collections::{HashMap, HashSet};

use gpui::{
    AppContext as _, Context, DragMoveEvent, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, ParentElement as _, Render, Styled as _, Subscription, Window, px,
};
use gpui_component::input::{Escape, InputEvent, InputState};
use gpui_component::{h_flex, v_flex};
use sage_acp_service::ProviderUsageSummaryDto;
use sage_core::time::now_millis;
use sage_domain::chat::AgentChatSplit;
use sage_domain::harness::{HarnessBrand, HarnessDefinition};
use sage_domain::project::ProjectListItem;
use sage_ui_model::ChatRailStatusViewModel;
use sage_workbench_store::{ChatPullRequest, PinnedAppRecord, SidebarEnrichment};

use crate::shell::splitter::{SplitterDrag, SplitterKind};
use crate::state::{ArchivedUndo, SidebarRailTab, SidebarSortBy, WorkbenchState};
use crate::theme::SagePalette;

use self::archived::render_archived_view;
use self::footer::{DoneTrayProps, render_done_footer, render_undo_archive_banner};
use self::list::{ListViewParams, collect_done_rows};
use self::menus::{PopoverRenderCtx, SidebarPopover, render_popover};
use self::rail::{RailProps, render_icon_rail};

pub(super) const MAX_RAIL_CHATS: usize = 100;
pub(super) const PROJECT_PREVIEW_LIMIT: usize = 6;
const NARROW_VIEWPORT_PX: f32 = 960.0;

pub(super) struct SidebarSnapshot {
    pub(super) palette: SagePalette,
    pub(super) collapsed: bool,
    pub(super) sidebar_width: f32,
    pub(super) rail_tab: SidebarRailTab,
    pub(super) sort_by: SidebarSortBy,
    pub(super) show_timestamps: bool,
    pub(super) show_badges: bool,
    pub(super) enrichment: SidebarEnrichment,
    pub(super) device_name: String,
    pub(super) done_tray_height: f32,
    pub(super) projects: Vec<ProjectListItem>,
    pub(super) unscoped_chats: Vec<ProjectListItem>,
    pub(super) harnesses: Vec<HarnessDefinition>,
    pub(super) chat_brands: HashMap<String, HarnessBrand>,
    pub(super) chat_diff_stats: HashMap<String, (u64, u64)>,
    pub(super) provider_usage: Option<ProviderUsageSummaryDto>,
    pub(super) pull_requests: HashMap<String, Vec<ChatPullRequest>>,
    pub(super) active_cid: Option<String>,
    pub(super) split_pair: Option<AgentChatSplit>,
    pub(super) done_ids: HashSet<String>,
    pub(super) undo_archive: Option<ArchivedUndo>,
}

impl SidebarSnapshot {
    fn capture(state: &WorkbenchState) -> Self {
        Self {
            palette: state.palette(),
            collapsed: state.sidebar_collapsed,
            sidebar_width: state.agent_sidebar_width,
            rail_tab: state.sidebar_rail_tab,
            sort_by: state.sidebar_sort_by,
            show_timestamps: state.sidebar_show_timestamps,
            show_badges: state.sidebar_show_badges,
            enrichment: state.sidebar_enrichment,
            device_name: state.local_device_name().to_owned(),
            done_tray_height: state.done_tray_height,
            projects: state.projects.clone(),
            unscoped_chats: state.unscoped_chats.clone(),
            harnesses: state.harnesses.clone(),
            chat_brands: state
                .chat_pages
                .iter()
                .filter_map(|(cid, loaded)| {
                    let bid = loaded.page.sessions.as_slice().last()?.binding_id.as_str();
                    let brand = state
                        .harnesses
                        .iter()
                        .find(|h| h.binding_id.as_deref() == Some(bid) || h.id == bid)
                        .and_then(|h| h.brand)?;
                    Some((cid.clone(), brand))
                })
                .collect(),
            chat_diff_stats: state
                .chat_pages
                .iter()
                .filter_map(|(cid, loaded)| {
                    let pid = loaded.view.project_id.as_str();
                    let files =
                        crate::state::chat_edited_files(pid, loaded, false, &state.turn_changes);
                    let add: u64 = files.iter().filter_map(|f| f.additions).sum();
                    let del: u64 = files.iter().filter_map(|f| f.deletions).sum();
                    (add > 0 || del > 0).then(|| (cid.clone(), (add, del)))
                })
                .collect(),
            provider_usage: state.provider_usage.clone(),
            pull_requests: state.chat_pull_requests.clone(),
            active_cid: state.active_chat_id.clone(),
            split_pair: state.split_chats.clone(),
            done_ids: state.done_chat_ids.clone(),
            undo_archive: state.undo_archive.clone(),
        }
    }
}

pub(super) struct AgentSidebar {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) focus_handle: FocusHandle,
    archive_filter: Entity<InputState>,
    pub(super) rename_input: Entity<InputState>,
    pub(super) renaming_chat: Option<(String, String)>,
    pub(super) confirm_delete_chat: Option<(String, String)>,
    pub(super) hovered_chat_id: Option<String>,
    pub(super) hovered_pr_chat_id: Option<String>,
    pub(super) hovered_usage_brand: Option<HarnessBrand>,
    pub(super) dismissed_hover_brand: Option<HarnessBrand>,
    pub(super) dismissed_usage_by_out: Option<HarnessBrand>,
    pub(super) expanded_projects: HashSet<String>,
    pub(super) expanded_all: HashSet<String>,
    pub(super) collapsed_buckets: HashSet<&'static str>,
    pub(super) done_expanded: bool,
    pub(super) done_show_all: bool,
    dragging_done_tray: bool,
    open_popover: Option<SidebarPopover>,
    pub(super) rail_statuses: HashMap<String, ChatRailStatusViewModel>,
    pub(super) read_marks: HashMap<String, i64>,
    pub(super) pinned_apps: Vec<PinnedAppRecord>,
    pub(super) last_rail_revision: u64,
    _subscriptions: Vec<Subscription>,
}

impl AgentSidebar {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let archive_filter =
            cx.new(|cx| InputState::new(window, cx).placeholder("Filter archived chats…"));
        let rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("Chat title…"));
        let initial_rev = state.read(cx).rail_revision;

        let _subscriptions = vec![
            cx.observe(&state, |this, state, cx| {
                let rev = state.read(cx).rail_revision;
                if rev != this.last_rail_revision {
                    this.last_rail_revision = rev;
                    this.refresh_chat_statuses(cx);
                }
                cx.notify();
            }),
            cx.subscribe(&archive_filter, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&rename_input, window, |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.commit_rename(cx);
                }
            }),
        ];

        let mut this = Self {
            state,
            focus_handle,
            archive_filter,
            rename_input,
            renaming_chat: None,
            confirm_delete_chat: None,
            hovered_chat_id: None,
            hovered_pr_chat_id: None,
            hovered_usage_brand: None,
            dismissed_hover_brand: None,
            dismissed_usage_by_out: None,
            expanded_projects: HashSet::new(),
            expanded_all: HashSet::new(),
            collapsed_buckets: HashSet::new(),
            done_expanded: false,
            done_show_all: false,
            dragging_done_tray: false,
            open_popover: None,
            rail_statuses: HashMap::new(),
            read_marks: HashMap::new(),
            pinned_apps: Vec::new(),
            last_rail_revision: initial_rev,
            _subscriptions,
        };
        this.refresh_chat_statuses(cx);
        this
    }

    fn handle_done_tray_drag(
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
        let desired = (bottom_y - cur_y - 68.0).max(96.0);
        self.state
            .update(cx, |s, cx| s.set_done_tray_height_live(desired, cx));
    }
}

impl Render for AgentSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.dragging_done_tray && !cx.has_active_drag() {
            self.dragging_done_tray = false;
            self.state.read(cx).persist_done_tray_height();
        }
        let this_entity = cx.entity();
        let snap = SidebarSnapshot::capture(self.state.read(cx));
        let narrow = window.viewport_size().width < px(NARROW_VIEWPORT_PX);
        let now_ms = now_millis();

        let effective_hover_brand = self
            .hovered_usage_brand
            .filter(|b| self.dismissed_hover_brand != Some(*b));
        let open_usage_brand = match self.open_popover {
            Some(SidebarPopover::ProviderUsage { brand }) => Some(brand),
            _ => effective_hover_brand,
        };

        let mut root = h_flex()
            .size_full()
            .relative()
            .bg(snap.palette.window)
            .track_focus(&self.focus_handle)
            .on_drag_move::<SplitterDrag>(cx.listener(|this, ev, _, cx| {
                this.handle_done_tray_drag(ev, cx);
            }))
            .on_drop::<SplitterDrag>(cx.listener(|this, _, _, cx| {
                this.dragging_done_tray = false;
                this.state.read(cx).persist_done_tray_height();
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "escape" && this.dismiss_transient(cx) {
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &Escape, _, cx| {
                if !this.dismiss_transient(cx) {
                    cx.propagate();
                }
            }))
            .child(render_icon_rail(
                &self.state,
                &this_entity,
                &RailProps {
                    active_tab: snap.rail_tab,
                    harnesses: &snap.harnesses,
                    pinned_apps: &self.pinned_apps,
                    provider_usage: snap.provider_usage.as_ref(),
                    device_name: &snap.device_name,
                    open_usage_brand,
                    now_ms,
                },
                snap.palette,
            ));

        if !snap.collapsed {
            let split_ids = snap
                .split_pair
                .as_ref()
                .map(|sp| (sp.primary_chat_id.as_str(), sp.secondary_chat_id.as_str()));

            let mut panel = v_flex()
                .flex_1()
                .min_w_0()
                .h_full()
                .pr(px(4.0))
                .pl(px(2.0))
                .child(self.render_header(snap.rail_tab, snap.palette, cx));

            if snap.rail_tab == SidebarRailTab::Archived {
                panel = panel.child(render_archived_view(
                    &self.state,
                    &this_entity,
                    &self.archive_filter,
                    self.confirm_delete_chat.as_ref(),
                    (&snap.projects, &snap.unscoped_chats),
                    snap.palette,
                    cx,
                ));
            } else {
                let params = ListViewParams {
                    rail_tab: snap.rail_tab,
                    sort_by: snap.sort_by,
                    projects: &snap.projects,
                    unscoped_chats: &snap.unscoped_chats,
                    harnesses: &snap.harnesses,
                    chat_brands: &snap.chat_brands,
                    chat_diff_stats: &snap.chat_diff_stats,
                    active_cid: snap.active_cid.as_deref(),
                    split_ids,
                    done_ids: &snap.done_ids,
                    device_name: &snap.device_name,
                    enrichment: snap.enrichment,
                    pull_requests: &snap.pull_requests,
                    show_badges: snap.show_badges,
                    show_timestamps: snap.show_timestamps,
                    now_ms,
                };
                panel = panel.child(self.render_chat_list(&params, snap.palette, cx));

                if snap.rail_tab == SidebarRailTab::Home {
                    let done_rows = collect_done_rows(&snap, now_ms);
                    if !done_rows.is_empty() {
                        panel = panel.child(render_done_footer(
                            &self.state,
                            &this_entity,
                            &DoneTrayProps {
                                rows: &done_rows,
                                expanded: self.done_expanded,
                                show_all: self.done_show_all,
                                tray_height: snap.done_tray_height,
                                dragging_handle: self.dragging_done_tray,
                                device_name: &snap.device_name,
                                enrichment: snap.enrichment,
                            },
                            snap.palette,
                        ));
                    }
                }
            }

            if let Some(undo) = &snap.undo_archive {
                panel = panel.child(render_undo_archive_banner(&self.state, undo, snap.palette));
            }

            root = root.child(panel);
        }

        // Click-anchored popover (ChatActions, ProjectActions, or clicked ProviderUsage).
        if let Some(popover) = &self.open_popover {
            let proj_pairs: Vec<(String, String)> = snap
                .projects
                .iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect();
            let ctx = PopoverRenderCtx {
                narrow,
                viewport_h: f32::from(window.viewport_size().height),
                enrichment: snap.enrichment,
                harnesses: &snap.harnesses,
                provider_usage: snap.provider_usage.as_ref(),
                now_ms,
            };
            root = root.child(render_popover(
                popover,
                &self.state,
                &this_entity,
                &ctx,
                &proj_pairs,
                snap.palette,
            ));
        } else if let Some(brand) = effective_hover_brand {
            root = root.child(self.render_usage_hover_overlay(brand, &snap, now_ms));
        } else if !snap.collapsed
            && !narrow
            && snap.enrichment.show_hover_overview
            && let Some(el) = self.render_thread_hover_overlay(&snap, now_ms)
        {
            root = root.child(el);
        }

        root
    }
}
