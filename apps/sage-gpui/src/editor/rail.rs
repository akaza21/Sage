//! Editor left card: the activity bar and the side bar view it opens.

use gpui::{App, Context, Entity, EventEmitter, Subscription, Window, prelude::*, px};
use gpui_component::input::InputEvent;
use gpui_component::{h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;

use crate::runtime::{BackendRuntime, MAX_GIT_CHANGES};
use crate::state::{EditorRailTab, WorkbenchState};

use super::rail_activity::{ACTIVITY_BAR_WIDTH_PX, render_activity_bar};
use super::rail_explorer::ExplorerState;
use super::rail_git::GitRailState;
use super::rail_outline::OutlineState;
use super::rail_search::SearchState;
use super::rail_search_model::SearchJumpTarget;
use crate::file_actions::FileMenu;

pub(super) enum EditorRailEvent {
    OpenFileMenu(FileMenu),
    FileMoved(MovedFile),
    JumpToLine(usize),
    JumpToMatch(SearchJumpTarget),
    OpenScopedDiff(ResourceRef, Option<GitDiffScope>),
}

pub(super) struct MovedFile {
    pub(super) project_id: String,
    pub(super) from: ResourceRef,
    pub(super) to: ResourceRef,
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

    pub(super) fn toggle_view(&mut self, view: EditorRailTab, cx: &mut Context<Self>) {
        self.state.update(cx, |st, cx| {
            st.sidebar_collapsed = st.editor_rail_tab == view && !st.sidebar_collapsed;
            st.editor_rail_tab = view;
            cx.notify();
        });
    }

    pub(super) fn reveal_active_file(&mut self, cx: &mut Context<Self>) {
        if let Some(file) = active_tab_resource(self.state.read(cx)) {
            self.explorer.files_open = true;
            self.explorer.selected_resource = Some(file.clone());
            self.explorer.reveal(&self.state, &file, cx);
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
        let base_max = (viewport_w - ACTIVITY_BAR_WIDTH_PX - docked_reserve - 240.0).max(200.0);
        // S-035: keep the Editor side panel compact on narrow viewports so editor text stays readable.
        let max_rail = if viewport_w <= 1040.0 {
            base_max.min((viewport_w * 0.28).max(200.0))
        } else {
            base_max
        };
        let effective_rail_w = rail_width.min(max_rail);

        let activity_bar =
            render_activity_bar((!collapsed).then_some(active_tab), dirty_count, palette, cx);
        let view = (!collapsed).then(|| match active_tab {
            EditorRailTab::Explorer => {
                let has_focus = self.explorer.focus.is_focused(window);
                self.explorer.render(self, has_focus, palette, cx)
            }
            EditorRailTab::Search => self.search.render(palette, cx),
            EditorRailTab::Git => self.git.render(self, palette, cx),
        });
        let trash_question = self.explorer.render_trash_question(palette, window, cx);
        h_flex()
            .h_full()
            .flex_shrink_0()
            .overflow_hidden()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.hairline)
            .bg(palette.card)
            .child(activity_bar)
            .children(trash_question)
            .children(view.map(|view| {
                v_flex()
                    .w(px(effective_rail_w))
                    .h_full()
                    .flex_shrink_0()
                    .overflow_hidden()
                    .border_l_1()
                    .border_color(palette.hairline)
                    .child(view)
            }))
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
    let (pid, resource) = st.active_editor_file()?;
    Some((pid.to_owned(), resource.clone()))
}

pub(super) fn active_tab_resource(st: &WorkbenchState) -> Option<ResourceRef> {
    let (pid, resource) = active_tab_project_resource(st)?;
    let active_pid = st.active_project.as_ref()?.id.as_str();
    (pid == active_pid).then_some(resource)
}
