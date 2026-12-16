//! Finalized Agent Mode Left Sidebar:
//! `48px` Icon Rail (with 3 individual ungrouped split-arc dual-limit provider rings)
//! + Urgency-ordered Inbox (`Needs input` -> `Ready to review` -> `Working`)
//! + Separate bottom-pinned drag-resizable `Done` tray (closed by default).

mod actions;
mod archived;
mod chat_menu;
mod filter_popover;
mod footer;
mod header;
mod hover_popover;
mod inbox_projection;
mod list;
mod menus;
mod project_menu;
mod rail;
mod row_actions;
mod rows;
mod snapshot;
mod state_ops;
mod usage_bars;
mod usage_popover;

use std::collections::{HashMap, HashSet};

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, Window, px,
};
use gpui_component::input::{Escape, InputEvent, InputState};
use gpui_component::{h_flex, v_flex};
use sage_core::time::now_millis;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::HarnessBrand;
use sage_ui_model::ChatRailStatusViewModel;
use sage_workbench_store::PinnedAppRecord;

use crate::shell::splitter::{SplitterDrag, SplitterKind};
use crate::state::{ActiveOverlay, SidebarRailTab, WorkbenchState};

use self::archived::render_archived_view;
use self::footer::{DoneTrayProps, render_done_footer};
use self::inbox_projection::collect_done_rows;
pub use self::inbox_projection::{
    InboxBucketStabilizer, InboxStatusBucket, classify_chat_bucket, is_chat_unread,
    is_empty_unsent_draft,
};
use self::list::ListViewParams;
use self::menus::{PopoverRenderCtx, SidebarPopover, render_popover};
use self::rail::{RailProps, render_icon_rail};
pub use self::row_actions::equalizer_bar_frames;
use self::state_ops::SidebarSnapshot;

pub(super) const MAX_RAIL_CHATS: usize = 100;
pub(super) const PROJECT_PREVIEW_LIMIT: usize = 6;
const NARROW_VIEWPORT_PX: f32 = 960.0;

pub(super) struct AgentSidebar {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) focus_handle: FocusHandle,
    archive_filter: Entity<InputState>,
    pub(super) rename_input: Entity<InputState>,
    pub(super) renaming_chat: Option<(String, String)>,
    pub(super) confirm_delete_chat: Option<(String, String)>,
    pub(super) hovered_chat_id: Option<String>,
    pub(super) hovered_pr_chat_id: Option<String>,
    pub(super) hovered_project_id: Option<String>,
    pub(super) more_press_chat_id: Option<String>,
    pub(super) more_press_project_id: Option<String>,
    sidebar_origin: crate::popover::BoundsCell,
    pub(super) hovered_usage_brand: Option<HarnessBrand>,
    pub(super) dismissed_hover_brand: Option<HarnessBrand>,
    pub(super) expanded_projects: HashSet<String>,
    pub(super) expanded_all: HashSet<String>,
    pub(super) collapsed_buckets: HashSet<&'static str>,
    pub(super) collapsed_inbox_projects: HashSet<String>,
    pub(super) inbox_buckets: InboxBucketStabilizer,
    pub(super) done_expanded: bool,
    pub(super) done_show_all: bool,
    pub(super) dragging_done_tray: bool,
    pub(super) drag_done_tray_height: Option<f32>,
    open_popover: Option<SidebarPopover>,
    pub(super) rail_statuses: HashMap<String, ChatRailStatusViewModel>,
    pub(super) read_marks: HashMap<String, i64>,
    pub(super) read_marks_loaded: bool,
    pub(super) statuses_loaded: bool,
    pub(super) chat_created_at: HashMap<String, i64>,
    pub(super) project_branches: HashMap<String, String>,
    pub(super) pinned_apps: Vec<PinnedAppRecord>,
    pub(super) last_rail_revision: u64,
    pub(super) last_pinned_apps_rev: u64,
    pub(super) last_git_revision: u64,
    pub(super) last_pinned_project_id: Option<String>,
    pub(super) status_refresh_gen: u64,
    pub(super) status_refresh_task: Option<Task<()>>,
    pub(super) was_agent_mode: bool,
    pub(super) last_overlay: Option<ActiveOverlay>,
    pub(super) last_rail_tab: SidebarRailTab,
    pub(super) last_active_cid: Option<String>,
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
        let s = state.read(cx);
        let initial_rev = s.rail_revision;
        let initial_pinned_rev = s.pinned_apps_rev;
        let initial_git_rev = s.git_revision;
        let was_agent_mode = s.window_mode == WorkbenchWindowMode::Agent;
        let last_overlay = s.overlay;
        let last_rail_tab = s.sidebar_rail_tab;
        let last_active_cid = s.active_chat_id.clone();

        let _subscriptions = vec![
            cx.observe(&state, |this, state, cx| this.sync_from_state(&state, cx)),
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
            cx.observe_window_activation(window, |this, window, cx| {
                if !window.is_window_active() {
                    this.clear_more_press_and_hover(cx);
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
            hovered_project_id: None,
            more_press_chat_id: None,
            more_press_project_id: None,
            sidebar_origin: crate::popover::BoundsCell::default(),
            hovered_usage_brand: None,
            dismissed_hover_brand: None,
            expanded_projects: HashSet::new(),
            expanded_all: HashSet::new(),
            collapsed_buckets: HashSet::new(),
            collapsed_inbox_projects: HashSet::new(),
            inbox_buckets: InboxBucketStabilizer::default(),
            done_expanded: false,
            done_show_all: false,
            dragging_done_tray: false,
            drag_done_tray_height: None,
            open_popover: None,
            rail_statuses: HashMap::new(),
            read_marks: HashMap::new(),
            read_marks_loaded: false,
            statuses_loaded: false,
            chat_created_at: HashMap::new(),
            project_branches: HashMap::new(),
            pinned_apps: Vec::new(),
            last_rail_revision: initial_rev,
            last_pinned_apps_rev: initial_pinned_rev,
            last_git_revision: initial_git_rev,
            last_pinned_project_id: None,
            status_refresh_gen: 0,
            status_refresh_task: None,
            was_agent_mode,
            last_overlay,
            last_rail_tab,
            last_active_cid,
            _subscriptions,
        };
        if was_agent_mode {
            this.refresh_chat_statuses(cx);
        }
        this
    }
}

impl Render for AgentSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.dragging_done_tray && !cx.has_active_drag() {
            self.finish_done_tray_drag(cx);
        }
        if !window.is_window_active()
            && self.open_popover.is_none()
            && self.more_press_chat_id.is_none()
        {
            self.inbox_buckets.reset();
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
            .id("agent-sidebar-root")
            .size_full()
            .relative()
            .bg(snap.palette.window)
            .track_focus(&self.focus_handle)
            .child(crate::popover::bounds_tracker(self.sidebar_origin.clone()))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !*hovered
                    && this.more_press_chat_id.is_none()
                    && this.more_press_project_id.is_none()
                    && (this.clear_hover_state() | this.inbox_buckets.set_hovered(false))
                {
                    cx.notify();
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| {
                this.clear_more_press_deferred(cx);
            }))
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.clear_more_press_and_hover(cx);
                }),
            )
            .on_drag_move::<SplitterDrag>(cx.listener(|this, ev, _, cx| {
                this.handle_done_tray_drag(ev, cx);
            }))
            .can_drop(|d, _, _| {
                d.downcast_ref::<SplitterDrag>()
                    .is_some_and(|s| s.kind == SplitterKind::DoneTray)
            })
            .on_drop::<SplitterDrag>(cx.listener(|this, _, _, cx| {
                this.finish_done_tray_drag(cx);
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
                .pb(px(6.0))
                .child(self.render_header(snap.rail_tab, snap.inbox_prefs, snap.palette, cx));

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
                let mut merged_branches = self.project_branches.clone();
                if let Some((pid, br)) = &snap.active_project_branch {
                    merged_branches.insert(pid.clone(), br.clone());
                }
                let params = ListViewParams {
                    rail_tab: snap.rail_tab,
                    sort_by: snap.sort_by,
                    projects: &snap.projects,
                    bootstrap_loaded: snap.bootstrap_loaded,
                    unscoped_chats: &snap.unscoped_chats,
                    harnesses: &snap.harnesses,
                    chat_brands: &snap.chat_brands,
                    chat_diff_stats: &snap.chat_diff_stats,
                    project_branches: &merged_branches,
                    active_cid: snap.active_cid.as_deref(),
                    split_ids,
                    done_ids: &snap.done_ids,
                    device_name: &snap.device_name,
                    enrichment: snap.enrichment,
                    inbox_prefs: snap.inbox_prefs,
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
                                tray_height: self
                                    .drag_done_tray_height
                                    .unwrap_or(snap.done_tray_height),
                                dragging_handle: self.dragging_done_tray,
                                device_name: &snap.device_name,
                                enrichment: snap.enrichment,
                                active_cid: snap.active_cid.as_deref(),
                                split_ids,
                                renaming_chat: self.renaming_chat.as_ref(),
                            },
                            snap.palette,
                            self,
                            cx,
                        ));
                    }
                }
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
            let proj_chat_counts: HashMap<String, usize> = snap
                .projects
                .iter()
                .map(|p| (p.id.clone(), p.rail_chats.len()))
                .collect();
            let container_origin = self.sidebar_origin.get().map_or((0.0, 40.0), |b| {
                (f32::from(b.origin.x), f32::from(b.origin.y))
            });
            let ctx = PopoverRenderCtx {
                narrow,
                viewport_w: f32::from(window.viewport_size().width),
                viewport_h: f32::from(window.viewport_size().height),
                container_origin,
                enrichment: snap.enrichment,
                inbox_prefs: snap.inbox_prefs,
                show_timestamps: snap.show_timestamps,
                show_badges: snap.show_badges,
                harnesses: &snap.harnesses,
                provider_usage: snap.provider_usage.as_ref(),
                proj_chat_counts: &proj_chat_counts,
                split_pair: snap.split_pair.as_ref(),
                now_ms,
            };
            root = root.child(render_popover(
                popover,
                &self.state,
                &this_entity,
                &ctx,
                &proj_pairs,
                snap.palette,
                cx,
            ));
        } else if !snap.has_overlay
            && let Some(brand) = effective_hover_brand
        {
            root = root.child(self.render_usage_hover_overlay(
                brand,
                &snap,
                f32::from(window.viewport_size().height),
                now_ms,
                &this_entity,
            ));
        } else if !snap.has_overlay
            && !snap.collapsed
            && !narrow
            && snap.rail_tab != SidebarRailTab::Archived
            && snap.enrichment.show_hover_overview
            && let Some(el) = self.render_thread_hover_overlay(&snap, now_ms)
        {
            root = root.child(el);
        }

        root
    }
}
