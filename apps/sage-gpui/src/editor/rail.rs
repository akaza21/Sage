//! Editor left card: the activity bar and the side bar view it opens.

use gpui::{
    App, Context, Entity, EventEmitter, Hsla, Pixels, Subscription, Window, prelude::*, px,
};
use gpui_component::input::InputEvent;
use gpui_component::{h_flex, v_flex};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_ui_model::EditorChatPopoverMode;

use crate::runtime::{BackendRuntime, MAX_GIT_CHANGES};
use crate::state::{EditorRailTab, WorkbenchState};
use crate::terminal::TerminalDock;
use crate::theme::SagePalette;

use super::code_document::{CodeDocument, MovedFile};
use super::code_tab::CodeTabView;
use super::rail_activity::{activity_bar_width, render_activity_bar};
use super::rail_explorer::ExplorerState;
use super::rail_git::GitRailState;
use super::rail_outline::{JumpToLine, Outline};
use super::rail_pull_request::render_pull_request_view;
use super::rail_pull_request_files::PullRequestFiles;
use super::rail_search::SearchState;
use super::rail_search_model::SearchJumpTarget;
use super::rail_timeline::Timeline;
use crate::file_actions::FileMenu;

const VIEW_MODE: &str = "scm.defaultViewMode";

pub(super) enum EditorRailEvent {
    OpenFileMenu(FileMenu),
    FileMoved(MovedFile),
    JumpToLine(usize),
    JumpToMatch(SearchJumpTarget),
    OpenScopedDiff(ResourceRef, Option<GitDiffScope>),
}

pub(super) struct EditorRail {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) explorer: ExplorerState,
    pub(super) search: SearchState,
    pub(super) git: GitRailState,
    pub(super) terminals: Entity<TerminalDock>,
    pub(super) outline: Entity<Outline>,
    pub(super) timeline: Entity<Timeline>,
    live_width: Option<f32>,
    last_mode: WorkbenchWindowMode,
    shows_branch_pr: bool,
    pull_request_files: Entity<PullRequestFiles>,
    last_git_rev: u64,
    last_settings_rev: u64,
    /// Active File / Diff resource the Explorer last revealed (`AGENTS.md`: Explorer follows it).
    revealed_resource: Option<ResourceRef>,
    was_search_visible: bool,
    _subs: Vec<Subscription>,
}

pub(crate) const SIDE_BAR_KEY_CONTEXT: &str = "EditorSideBar";

impl EventEmitter<EditorRailEvent> for EditorRail {}

impl EditorRail {
    pub(super) fn change_color(
        &self,
        resource: &ResourceRef,
        palette: &SagePalette,
    ) -> Option<Hsla> {
        let (_, tone) = self.explorer.change_of(resource)?;
        Some(tone.color(palette))
    }

    pub(super) fn new(
        state: Entity<WorkbenchState>,
        terminals: Entity<TerminalDock>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let explorer = ExplorerState::new(window, cx);
        let search = SearchState::new(window, cx);
        let mut git = GitRailState::new(&state, window, cx);
        git.default_view_mode = state.read(cx).editor_settings.get(VIEW_MODE).cloned();
        let explorer_crud_sub = cx.subscribe_in(
            &explorer.crud_input,
            window,
            |this, _, ev: &InputEvent, _, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.submit_crud(cx);
                }
            },
        );
        let state_sub = cx.observe(&state, |this, _, cx| {
            this.sync_project(cx);
            if this.state.read(cx).window_mode == WorkbenchWindowMode::Editor {
                this.state
                    .update(cx, |state, cx| state.ensure_thread_list(cx));
            }
            cx.notify();
        });
        let outline = cx.new(|_| Outline::new(state.clone()));
        let timeline = cx.new(|_| Timeline::new(state.clone()));
        let pull_request_files = cx.new(|_| PullRequestFiles::new(state.clone()));
        let outline_sub = cx.subscribe(&outline, |_, _, JumpToLine(line), cx| {
            cx.emit(EditorRailEvent::JumpToLine(*line));
        });
        let (initial_mode, initial_git_rev, initial_settings_rev, initial_branch_pr) = {
            let st = state.read(cx);
            (
                st.window_mode,
                st.git_revision,
                st.editor_settings_revision,
                st.shows_branch_pull_requests(),
            )
        };
        let mut this = Self {
            state,
            explorer,
            search,
            git,
            terminals,
            outline,
            timeline,
            live_width: None,
            last_mode: initial_mode,
            shows_branch_pr: initial_branch_pr,
            pull_request_files,
            last_git_rev: initial_git_rev,
            last_settings_rev: initial_settings_rev,
            revealed_resource: None,
            was_search_visible: false,
            _subs: vec![explorer_crud_sub, state_sub, outline_sub],
        };
        this.explorer.read_changes(this.state.read(cx));
        this.sync_project(cx);
        this
    }

    pub(super) fn set_live_width(&mut self, width: Option<f32>, cx: &mut Context<Self>) {
        if self.live_width != width {
            self.live_width = width;
            cx.notify();
        }
    }

    pub(super) fn full_width(&self, window: &Window, cx: &App) -> Pixels {
        let state = self.state.read(cx);
        let view = if state.sidebar_collapsed {
            0.0
        } else {
            self.view_width(window, cx)
        };
        px(activity_bar_width(state) + 2.0 + view)
    }

    fn view_width(&self, window: &Window, cx: &App) -> f32 {
        let state = self.state.read(cx);
        let viewport = f32::from(window.viewport_size().width);
        let chat = match state.editor_chat_mode() {
            EditorChatPopoverMode::Docked => 360.0,
            _ => 0.0,
        };
        let widest = (viewport - activity_bar_width(state) - chat - 240.0).max(200.0);
        let widest = if viewport <= 1040.0 {
            widest.min((viewport * 0.28).max(200.0))
        } else {
            widest
        };
        let width = self.live_width.unwrap_or(state.editor_tool_rail_width);
        width.min(widest)
    }

    pub(super) fn follow_file(
        &self,
        code: Option<Entity<CodeTabView>>,
        document: Option<Entity<CodeDocument>>,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        if state.sidebar_collapsed || state.editor_rail_tab != EditorRailTab::Explorer {
            return;
        }
        let (file, revision) = (active_tab_project_resource(state), state.git_revision);
        self.timeline.update(cx, |timeline, cx| {
            timeline.follow(file.clone(), revision, cx)
        });
        self.outline.update(cx, |outline, cx| {
            outline.follow(file, code, document, revision, cx)
        });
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

    fn sync_project(&mut self, cx: &mut Context<Self>) {
        let (
            pid,
            mode,
            git_rev,
            settings_rev,
            active,
            shows_branch_pr,
            shows_pull_request,
            git_rail_visible,
        ) = {
            let st = self.state.read(cx);
            (
                st.active_project.as_ref().map(|p| p.id.clone()),
                st.window_mode,
                st.git_revision,
                st.editor_settings_revision,
                active_tab_resource(st),
                st.shows_branch_pull_requests(),
                st.shows_pull_request_view(),
                st.window_mode == WorkbenchWindowMode::Editor
                    && !st.sidebar_collapsed
                    && st.editor_rail_tab == EditorRailTab::Git,
            )
        };
        if std::mem::replace(&mut self.shows_branch_pr, shows_branch_pr) != shows_branch_pr {
            self.state.read(cx).sync_branch_pull_requests();
        }
        if shows_pull_request {
            self.pull_request_files
                .update(cx, |files, cx| files.follow_branch(cx));
        }
        let in_editor = mode == WorkbenchWindowMode::Editor;
        let entered_editor = in_editor && self.last_mode != WorkbenchWindowMode::Editor;
        let repo_changed = git_rev != self.last_git_rev;
        self.last_mode = mode;
        self.last_git_rev = git_rev;
        let settings_changed =
            std::mem::replace(&mut self.last_settings_rev, settings_rev) != settings_rev;
        if repo_changed || settings_changed {
            self.explorer.read_changes(self.state.read(cx));
        }
        if settings_changed {
            self.state
                .update(cx, |state, cx| state.show_active_line_highlight(cx));
            let view_mode = self.state.read(cx).editor_settings.get(VIEW_MODE).cloned();
            if self.git.default_view_mode != view_mode {
                self.git.default_view_mode = view_mode;
                self.git.view_mode_override = None;
            }
        }
        let reveal = in_editor && active.is_some() && active != self.revealed_resource;
        if in_editor {
            self.revealed_resource = active;
        }

        let dirty_explorer = pid.as_deref().is_some_and(|p| {
            self.state
                .read(cx)
                .runtime
                .repo_state()
                .has_dirty_explorer_dirs(p)
        });
        if pid.as_deref() != self.explorer.tree.project_id() {
            self.search.clear();
            self.git.reset_ephemeral();
            self.explorer
                .reset_for_project(&self.state, pid.clone(), cx);
        } else if in_editor
            && (entered_editor || repo_changed || settings_changed || dirty_explorer)
            && !reveal
        {
            self.explorer.refresh(&self.state, cx);
        }
        self.sync_git_rail(pid.as_deref(), git_rail_visible, repo_changed, cx);
        if reveal && let Some(res) = self.revealed_resource.clone() {
            self.explorer.reveal(&self.state, &res, cx);
        }
    }
}

impl Render for EditorRail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let roots: Vec<(String, Option<String>)> = self
            .state
            .read(cx)
            .repositories
            .roots
            .iter()
            .map(|root| (root.root_id.clone(), root.branch.clone()))
            .collect();
        self.git
            .sync_inputs_and_clears(&self.state, &roots, window, cx);
        self.explorer.sync_crud_input(window, cx);
        let project_id = self.explorer.tree.project_id().map(str::to_owned);
        let (palette, active_tab, collapsed, dirty_count, bar_width, is_right) = {
            let st = self.state.read(cx);
            let dirty: usize = st.repositories.roots.iter().map(|r| r.changes.len()).sum();
            (
                st.palette(),
                st.editor_rail_tab,
                st.sidebar_collapsed,
                dirty.min(MAX_GIT_CHANGES),
                activity_bar_width(st),
                st.is_editor_side_bar_right(),
            )
        };
        let search_visible = !collapsed && active_tab == EditorRailTab::Search;
        if search_visible && !self.was_search_visible {
            self.search.focus_input(window, cx);
        }
        self.was_search_visible = search_visible;

        let open_view = (!collapsed).then_some(active_tab);
        let activity_bar = render_activity_bar(open_view, dirty_count, bar_width, palette, cx);
        let view = (!collapsed).then(|| match active_tab {
            EditorRailTab::Explorer => {
                let has_focus = self.explorer.focus.is_focused(window);
                self.explorer.render(self, has_focus, palette, cx)
            }
            EditorRailTab::Search => {
                let project = project_id.as_deref();
                let width = self.view_width(window, cx);
                self.search.render(width, project, palette, window, cx)
            }
            EditorRailTab::Git => {
                let view = self.git.render(self, palette, window, cx);
                self.settle_list(window, cx);
                view
            }
            EditorRailTab::PullRequest => {
                render_pull_request_view(self.state.read(cx), &self.pull_request_files, palette)
            }
        });
        let trash_question = self.explorer.render_trash_question(palette, window, cx);
        h_flex()
            .key_context(SIDE_BAR_KEY_CONTEXT)
            .size_full()
            .when(is_right, |rail| rail.flex_row_reverse())
            .overflow_hidden()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.hairline)
            .bg(palette.card)
            .child(activity_bar)
            .children(trash_question)
            .children(view.map(|view| {
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .map(|view| {
                        if is_right {
                            view.border_r_1()
                        } else {
                            view.border_l_1()
                        }
                    })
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
    if resource.is_untitled() {
        return None;
    }
    Some((pid.to_owned(), resource.clone()))
}

pub(super) fn active_tab_resource(st: &WorkbenchState) -> Option<ResourceRef> {
    let (pid, resource) = active_tab_project_resource(st)?;
    let active_pid = st.active_project.as_ref()?.id.as_str();
    (pid == active_pid).then_some(resource)
}
