//! Editor Mode left chrome: `48px` Activity Rail (`Explorer`, `Search`, `Git` with
//! dirty count badge, `Outline`) + collapsible sidebar panel on `#161615` tray.

use gpui::{App, Context, Entity, EventEmitter, Subscription, Window, prelude::*, px};
use gpui_component::input::InputEvent;
use gpui_component::{h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;

use crate::runtime::{BackendRuntime, MAX_GIT_CHANGES};
use crate::state::{EditorRailTab, WorkbenchState};

use super::rail_activity::{
    ACTIVITY_RAIL_WIDTH_PX, ActivityRailCallbacks, RailTooltipAnchor, render_activity_rail,
    render_rail_tooltip,
};
use super::rail_explorer::ExplorerState;
use super::rail_git::GitRailState;
use super::rail_outline::OutlineState;
use super::rail_search::SearchState;
use super::rail_search_model::SearchJumpTarget;

pub(super) enum EditorRailEvent {
    JumpToLine(usize),
    JumpToMatch(SearchJumpTarget),
    OpenScopedDiff(ResourceRef, Option<GitDiffScope>),
}

pub(super) struct EditorRail {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) explorer: ExplorerState,
    pub(super) search: SearchState,
    pub(super) git: GitRailState,
    pub(super) outline: OutlineState,
    live_width: Option<f32>,
    last_mode: WorkbenchWindowMode,
    last_git_rev: u64,
    /// Active File / Diff resource the Explorer last revealed (`AGENTS.md`: Explorer follows it).
    revealed_resource: Option<ResourceRef>,
    was_search_visible: bool,
    pub(super) hovered_rail_tip: Option<(RailTooltipAnchor, &'static str)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<EditorRailEvent> for EditorRail {}

impl EditorRail {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let explorer = ExplorerState::new(window, cx);
        let search = SearchState::new(window, cx);
        let git = GitRailState::new(window, cx);
        let explorer_crud_sub = cx.subscribe_in(
            &explorer.crud_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.explorer.submit_crud(&this.state, cx);
                }
            },
        );
        let branch_sub = cx.subscribe_in(
            &git.branch_input,
            window,
            |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => cx.notify(),
                InputEvent::PressEnter { .. } => {
                    if let Some(rid) = this.git.branch_picker_root.clone() {
                        this.git.create_branch(&this.state, rid, cx);
                    }
                }
                _ => {}
            },
        );
        let state_sub = cx.observe(&state, |this, _, cx| {
            this.sync_project_and_outline(cx);
            cx.notify();
        });
        let (initial_mode, initial_git_rev) = {
            let st = state.read(cx);
            (st.window_mode, st.git_revision)
        };
        let mut this = Self {
            state,
            explorer,
            search,
            git,
            outline: OutlineState::new(),
            live_width: None,
            last_mode: initial_mode,
            last_git_rev: initial_git_rev,
            revealed_resource: None,
            was_search_visible: false,
            hovered_rail_tip: None,
            _subs: vec![explorer_crud_sub, branch_sub, state_sub],
        };
        this.sync_project_and_outline(cx);
        this
    }

    pub(super) fn set_live_width(&mut self, width: Option<f32>, cx: &mut Context<Self>) {
        if self.live_width != width {
            self.live_width = width;
            cx.notify();
        }
    }

    fn sync_project_and_outline(&mut self, cx: &mut Context<Self>) {
        let (pid, mode, git_rev, active) = {
            let st = self.state.read(cx);
            (
                st.active_project.as_ref().map(|p| p.id.clone()),
                st.window_mode,
                st.git_revision,
                active_tab_resource(st),
            )
        };
        let in_editor = mode == WorkbenchWindowMode::Editor;
        let entered_editor = in_editor && self.last_mode != WorkbenchWindowMode::Editor;
        let repo_changed = git_rev != self.last_git_rev;
        if mode != self.last_mode {
            self.hovered_rail_tip = None;
        }
        self.last_mode = mode;
        self.last_git_rev = git_rev;
        let reveal = in_editor && active.is_some() && active != self.revealed_resource;
        if in_editor {
            self.revealed_resource = active;
        }

        if pid.as_deref() != self.explorer.tree.project_id() {
            self.search.clear();
            self.outline.clear();
            self.git.reset_ephemeral();
            self.explorer.reset_for_project(&self.state, pid, cx);
        } else if in_editor && (entered_editor || repo_changed) && !reveal {
            self.explorer.refresh(&self.state, cx);
        }
        if reveal && let Some(res) = self.revealed_resource.clone() {
            self.explorer.reveal(&self.state, &res, cx);
        }
        self.outline.refresh_if_needed(&self.state, false, cx);
    }
}

impl Render for EditorRail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root_ids: Vec<String> = self
            .state
            .read(cx)
            .repositories
            .roots
            .iter()
            .map(|r| r.root_id.clone())
            .collect();
        self.git.sync_inputs_and_clears(&root_ids, window, cx);
        self.explorer.sync_crud_input(window, cx);
        let project_id = self.explorer.tree.project_id().map(str::to_owned);
        let (palette, active_tab, collapsed, rail_width, is_docked, dirty_count) = {
            let st = self.state.read(cx);
            let dirty: usize = st.repositories.roots.iter().map(|r| r.changes.len()).sum();
            let docked =
                st.editor_review.session.as_ref().is_some_and(|s| {
                    s.popover_mode == sage_ui_model::EditorChatPopoverMode::Docked
                });
            (
                st.palette(),
                st.editor_rail_tab,
                st.sidebar_collapsed,
                self.live_width.unwrap_or(st.editor_tool_rail_width),
                docked,
                dirty.min(MAX_GIT_CHANGES),
            )
        };
        let search_visible = !collapsed && active_tab == EditorRailTab::Search;
        if search_visible && !self.was_search_visible {
            self.search.focus_input(window, cx);
        }
        self.was_search_visible = search_visible;

        let viewport_w = f32::from(window.viewport_size().width);
        let docked_reserve = if is_docked { 360.0 } else { 0.0 };
        let base_max = (viewport_w - ACTIVITY_RAIL_WIDTH_PX - docked_reserve - 240.0).max(200.0);
        // S-035: keep the Editor side panel compact on narrow viewports so editor text stays readable.
        let max_rail = if viewport_w <= 1040.0 {
            base_max.min((viewport_w * 0.28).max(200.0))
        } else {
            base_max
        };
        let effective_rail_w = rail_width.min(max_rail);

        let rail_ent = cx.entity();
        let hover_ent = rail_ent.clone();
        let tab_ent = rail_ent.clone();
        let settings_ent = rail_ent;
        let activity = render_activity_rail(
            active_tab,
            collapsed,
            dirty_count,
            palette,
            ActivityRailCallbacks {
                on_hover_tip: std::rc::Rc::new(move |anchor, tip, hovered, cx| {
                    hover_ent.update(cx, |this, cx| {
                        if hovered {
                            this.hovered_rail_tip = Some((anchor, tip));
                        } else if this.hovered_rail_tip.is_some_and(|(a, _)| a == anchor) {
                            this.hovered_rail_tip = None;
                        }
                        cx.notify();
                    });
                }),
                on_select_tab: std::rc::Rc::new(move |tab, cx| {
                    tab_ent.update(cx, |this, cx| {
                        this.hovered_rail_tip = None;
                        this.state.update(cx, |st, cx| {
                            if st.editor_rail_tab == tab && !st.sidebar_collapsed {
                                st.sidebar_collapsed = true;
                            } else {
                                st.editor_rail_tab = tab;
                                st.sidebar_collapsed = false;
                            }
                            cx.notify();
                        });
                        if tab == EditorRailTab::Outline {
                            this.outline.refresh_if_needed(&this.state, true, cx);
                        }
                    });
                }),
                on_open_settings: Box::new(move |cx| {
                    settings_ent.update(cx, |this, cx| {
                        this.hovered_rail_tip = None;
                        this.state.update(cx, |s, cx| s.open_settings(cx));
                    });
                }),
            },
        );
        let rail_tooltip = render_rail_tooltip(self.hovered_rail_tip, palette);
        let mut root = h_flex()
            .relative()
            .h_full()
            .flex_shrink_0()
            .bg(palette.window)
            .overflow_hidden()
            .child(activity)
            .when_some(rail_tooltip, |el, tip| el.child(tip));

        if !collapsed {
            let panel = match active_tab {
                EditorRailTab::Explorer => self.explorer.render(self, palette, cx),
                EditorRailTab::Search => {
                    self.search
                        .render(palette, project_id.as_deref(), window, cx)
                }
                EditorRailTab::Git => self.git.render(self, palette, cx),
                EditorRailTab::Outline => self.outline.render(palette, cx),
            };
            root = root.child(
                v_flex()
                    .w(px(effective_rail_w))
                    .h_full()
                    .flex_shrink_0()
                    .bg(palette.window)
                    .overflow_hidden()
                    .child(panel),
            );
        }
        root
    }
}

pub(super) fn project_and_runtime(
    state: &Entity<WorkbenchState>,
    cx: &App,
) -> Option<(String, BackendRuntime)> {
    let st = state.read(cx);
    let pid = st.active_project.as_ref()?.id.clone();
    Some((pid, st.runtime.clone()))
}

pub(super) fn active_tab_project_resource(st: &WorkbenchState) -> Option<(String, ResourceRef)> {
    let active_id = st.active_editor_tab_id.as_deref()?;
    let tab = st.editor_tabs.iter().find(|t| t.id == active_id)?;
    let (pid, resource) = tab.kind.project_resource()?;
    Some((pid.to_owned(), resource.clone()))
}

pub(super) fn active_tab_resource(st: &WorkbenchState) -> Option<ResourceRef> {
    let (pid, resource) = active_tab_project_resource(st)?;
    let active_pid = st.active_project.as_ref()?.id.as_str();
    (pid == active_pid).then_some(resource)
}
