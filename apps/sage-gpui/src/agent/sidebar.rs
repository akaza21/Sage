//! Agent Mode `sage-ui-refresh` Left Sidebar (`S01–S17`):
//! `48px` Icon Rail + `256px` Navigation Panel.

mod actions;
mod archived;
mod chat_menu;
mod footer;
mod header;
mod list;
mod menus;
mod options_menu;
mod project_menu;
mod rail;
mod rows;
mod state_ops;

use std::collections::{HashMap, HashSet};

use gpui::{
    AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, Render, Styled as _, Subscription, Window, px,
};
use gpui_component::input::{Escape, InputEvent, InputState};
use gpui_component::{h_flex, v_flex};
use sage_core::time::now_millis;
use sage_domain::chat::AgentChatSplit;
use sage_domain::harness::HarnessDefinition;
use sage_domain::project::ProjectListItem;
use sage_ui_model::ChatRailStatusViewModel;
use sage_workbench_store::PinnedAppRecord;

use crate::state::{ArchivedUndo, SidebarGroupBy, SidebarRailTab, SidebarSortBy, WorkbenchState};
use crate::theme::SagePalette;

use self::archived::render_archived_view;
use self::footer::{render_done_footer, render_undo_archive_banner};
use self::list::{ListViewParams, collect_done_rows};
use self::menus::{OptionsSnapshot, SidebarPopover, render_popover};
use self::rail::render_icon_rail;

pub(super) const MAX_RAIL_CHATS: usize = 100;
pub(super) const MAX_PINNED_CHATS: usize = 32;
pub(super) const PROJECT_PREVIEW_LIMIT: usize = 6;
const NARROW_VIEWPORT_PX: f32 = 960.0;

struct SidebarSnapshot {
    palette: SagePalette,
    collapsed: bool,
    rail_tab: SidebarRailTab,
    group_by: SidebarGroupBy,
    sort_by: SidebarSortBy,
    show_subtitle: bool,
    show_timestamps: bool,
    show_badges: bool,
    auto_pin: bool,
    projects: Vec<ProjectListItem>,
    unscoped_chats: Vec<ProjectListItem>,
    harnesses: Vec<HarnessDefinition>,
    active_cid: Option<String>,
    split_pair: Option<AgentChatSplit>,
    done_ids: HashSet<String>,
    undo_archive: Option<ArchivedUndo>,
}

impl SidebarSnapshot {
    fn capture(state: &WorkbenchState) -> Self {
        Self {
            palette: SagePalette::for_ui_theme(state.theme),
            collapsed: state.sidebar_collapsed,
            rail_tab: state.sidebar_rail_tab,
            group_by: state.sidebar_group_by,
            sort_by: state.sidebar_sort_by,
            show_subtitle: state.sidebar_show_subtitle,
            show_timestamps: state.sidebar_show_timestamps,
            show_badges: state.sidebar_show_badges,
            auto_pin: state.sidebar_auto_pin,
            projects: state.projects.clone(),
            unscoped_chats: state.unscoped_chats.clone(),
            harnesses: state.harnesses.clone(),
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
    pub(super) expanded_projects: HashSet<String>,
    pub(super) expanded_all: HashSet<String>,
    pub(super) done_expanded: bool,
    open_popover: Option<SidebarPopover>,
    pub(super) suppress_options_press: bool,
    pub(super) suppress_options_click: bool,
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
            expanded_projects: HashSet::new(),
            expanded_all: HashSet::new(),
            done_expanded: false,
            open_popover: None,
            suppress_options_press: false,
            suppress_options_click: false,
            rail_statuses: HashMap::new(),
            read_marks: HashMap::new(),
            pinned_apps: Vec::new(),
            last_rail_revision: initial_rev,
            _subscriptions,
        };
        this.refresh_chat_statuses(cx);
        this
    }
}

impl Render for AgentSidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this_entity = cx.entity();
        let snap = SidebarSnapshot::capture(self.state.read(cx));
        let narrow = window.viewport_size().width < px(NARROW_VIEWPORT_PX);

        let mut root = h_flex()
            .size_full()
            .relative()
            .bg(snap.palette.window)
            .track_focus(&self.focus_handle)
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
                snap.rail_tab,
                &snap.harnesses,
                &self.pinned_apps,
                snap.palette,
            ));

        if snap.collapsed {
            return root;
        }

        let now_ms = now_millis();
        let split_ids = snap
            .split_pair
            .as_ref()
            .map(|sp| (sp.primary_chat_id.as_str(), sp.secondary_chat_id.as_str()));

        let mut panel = v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .pt(px(4.0))
            .pr(px(8.0))
            .pl(px(4.0))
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
                group_by: snap.group_by,
                sort_by: snap.sort_by,
                projects: &snap.projects,
                unscoped_chats: &snap.unscoped_chats,
                active_cid: snap.active_cid.as_deref(),
                split_ids,
                done_ids: &snap.done_ids,
                show_subtitle: snap.show_subtitle,
                show_badges: snap.show_badges,
                show_timestamps: snap.show_timestamps,
                now_ms,
            };
            panel = panel.child(self.render_chat_list(&params, snap.palette, cx));

            if !(snap.rail_tab == SidebarRailTab::Home && snap.group_by == SidebarGroupBy::Status) {
                let done_rows = collect_done_rows(
                    &snap.projects,
                    &snap.unscoped_chats,
                    &snap.done_ids,
                    snap.show_timestamps,
                    now_ms,
                );
                if !done_rows.is_empty() {
                    panel = panel.child(render_done_footer(
                        &self.state,
                        &this_entity,
                        &done_rows,
                        self.done_expanded,
                        snap.palette,
                    ));
                }
            }
        }

        if let Some(undo) = &snap.undo_archive {
            panel = panel.child(render_undo_archive_banner(&self.state, undo, snap.palette));
        }

        root = root.child(panel);

        if let Some(popover) = &self.open_popover {
            let proj_pairs: Vec<(String, String)> = snap
                .projects
                .iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect();
            let opts = OptionsSnapshot {
                group_by: snap.group_by,
                sort_by: snap.sort_by,
                archived_only: snap.rail_tab == SidebarRailTab::Archived,
                show_subtitle: snap.show_subtitle,
                show_timestamps: snap.show_timestamps,
                show_badges: snap.show_badges,
                auto_pin: snap.auto_pin,
                narrow,
            };
            root = root.child(render_popover(
                popover,
                &self.state,
                &this_entity,
                &opts,
                &proj_pairs,
                snap.palette,
            ));
        }

        root
    }
}
