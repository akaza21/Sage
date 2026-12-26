//! Editor left card: the activity bar and the side bar view it opens.

#[path = "rail_problems.rs"]
pub(super) mod rail_problems;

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

use self::rail_problems::{ProblemsEvent, ProblemsPanel, apply_problem_jump, problem_badge_count};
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
    pub(super) problems: Entity<ProblemsPanel>,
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
        Some(self.explorer.change_of(resource)?.1.color(palette))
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
                this.state.update(cx, |s, cx| s.ensure_thread_list(cx));
            }
            cx.notify();
        });
        let (outline, timeline, pull_request_files) = (
            cx.new(|_| Outline::new(state.clone())),
            cx.new(|_| Timeline::new(state.clone())),
            cx.new(|_| PullRequestFiles::new(state.clone())),
        );
        let initial_rail_tab = state.read(cx).editor_rail_tab;
        let problems = cx.new(|cx| ProblemsPanel::new(state.clone(), initial_rail_tab, cx));
        let subs = vec![
            explorer_crud_sub,
            state_sub,
            cx.subscribe(&outline, |_, _, JumpToLine(line), cx| {
                cx.emit(EditorRailEvent::JumpToLine(*line))
            }),
            cx.subscribe(&problems, |this, _, ev: &ProblemsEvent, cx| {
                let jump = apply_problem_jump(&this.state, ev, cx);
                cx.emit(EditorRailEvent::JumpToMatch(jump));
            }),
        ];
        let (initial_mode, initial_git_rev, initial_settings_rev, initial_branch_pr) = {
            let st = state.read(cx);
            st.runtime
                .lsp()
                .set_editor_active(st.window_mode == WorkbenchWindowMode::Editor);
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
            problems,
            live_width: None,
            last_mode: initial_mode,
            shows_branch_pr: initial_branch_pr,
            pull_request_files,
            last_git_rev: initial_git_rev,
            last_settings_rev: initial_settings_rev,
            revealed_resource: None,
            was_search_visible: false,
            _subs: subs,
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
        let vp = f32::from(window.viewport_size().width);
        let chat = if matches!(state.editor_chat_mode(), EditorChatPopoverMode::Docked) {
            360.0
        } else {
            0.0
        };
        let mut widest = (vp - activity_bar_width(state) - chat - 240.0).max(200.0);
        if vp <= 1040.0 {
            widest = widest.min((vp * 0.28).max(200.0));
        }
        self.live_width
            .unwrap_or(state.editor_tool_rail_width)
            .min(widest)
    }

    pub(super) fn follow_file(
        &self,
        code: Option<Entity<CodeTabView>>,
        document: Option<Entity<CodeDocument>>,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        if state.sidebar_collapsed
            || self.problems.read(cx).open
            || state.editor_rail_tab != EditorRailTab::Explorer
        {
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
        self.problems.update(cx, |p, _| p.open = false);
        self.state.update(cx, |st, cx| {
            st.sidebar_collapsed = st.editor_rail_tab == view && !st.sidebar_collapsed;
            st.editor_rail_tab = view;
            cx.notify();
        });
    }

    pub(super) fn toggle_problems(&mut self, cx: &mut Context<Self>) {
        self.problems.update(cx, |p, cx| p.set_open(true, cx));
    }

    pub(super) fn show_problems(&mut self, cx: &mut Context<Self>) {
        self.problems.update(cx, |p, cx| p.set_open(false, cx));
    }

    pub(super) fn reveal_active_file(&mut self, cx: &mut Context<Self>) {
        if let Some(file) = active_tab_resource(self.state.read(cx)) {
            self.explorer.files_open = true;
            self.explorer.selected_resource = Some(file.clone());
            self.explorer.reveal(&self.state, &file, cx);
        }
    }

    fn sync_project(&mut self, cx: &mut Context<Self>) {
        let (problems_open, rail_tab) = (
            self.problems.read(cx).open,
            self.state.read(cx).editor_rail_tab,
        );
        self.problems.update(cx, |p, _| p.sync_rail_tab(rail_tab));
        let (pid, mode, git_rev, settings_rev, active, shows_pr, git_visible, dirty_exp, view_mode) = {
            let st = self.state.read(cx);
            let pid = st.active_project.as_ref().map(|p| p.id.clone());
            let in_editor = st.window_mode == WorkbenchWindowMode::Editor;
            let prev_mode = std::mem::replace(&mut self.last_mode, st.window_mode);
            if st.window_mode != prev_mode {
                st.runtime.lsp().set_editor_active(in_editor);
            }
            let shows_branch_pr = st.shows_branch_pull_requests();
            if std::mem::replace(&mut self.shows_branch_pr, shows_branch_pr) != shows_branch_pr {
                st.sync_branch_pull_requests();
            }
            let dirty_exp = pid
                .as_deref()
                .is_some_and(|p| st.runtime.repo_state().has_dirty_explorer_dirs(p));
            let gv = in_editor
                && !st.sidebar_collapsed
                && !problems_open
                && rail_tab == EditorRailTab::Git;
            (
                (pid, prev_mode),
                st.window_mode,
                st.git_revision,
                st.editor_settings_revision,
                active_tab_resource(st),
                st.shows_pull_request_view(),
                gv,
                dirty_exp,
                st.editor_settings.get(VIEW_MODE).cloned(),
            )
        };
        let (pid, prev_mode) = pid;
        let in_editor = mode == WorkbenchWindowMode::Editor;
        if shows_pr {
            self.pull_request_files
                .update(cx, |f, cx| f.follow_branch(cx));
        }
        let repo_changed = std::mem::replace(&mut self.last_git_rev, git_rev) != git_rev;
        let cfg_changed =
            std::mem::replace(&mut self.last_settings_rev, settings_rev) != settings_rev;
        if repo_changed || cfg_changed {
            self.explorer.read_changes(self.state.read(cx));
        }
        if cfg_changed {
            self.state
                .update(cx, |s, cx| s.show_active_line_highlight(cx));
            if self.git.default_view_mode != view_mode {
                (self.git.default_view_mode, self.git.view_mode_override) = (view_mode, None);
            }
        }
        let reveal = in_editor && active.is_some() && active != self.revealed_resource;
        if in_editor {
            self.revealed_resource = active;
        }
        let entered = in_editor && prev_mode != WorkbenchWindowMode::Editor;
        if pid.as_deref() != self.explorer.tree.project_id() {
            self.search.clear();
            self.git.reset_ephemeral();
            self.explorer
                .reset_for_project(&self.state, pid.clone(), cx);
        } else if in_editor && (entered || repo_changed || cfg_changed || dirty_exp) && !reveal {
            self.explorer.refresh(&self.state, cx);
        }
        self.sync_git_rail(pid.as_deref(), git_visible, repo_changed, cx);
        if reveal && let Some(res) = self.revealed_resource.clone() {
            self.explorer.reveal(&self.state, &res, cx);
        }
    }
}

impl Render for EditorRail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (roots, project_id, problems_open) = (
            self.state
                .read(cx)
                .repositories
                .roots
                .iter()
                .map(|r| (r.root_id.clone(), r.branch.clone()))
                .collect::<Vec<_>>(),
            self.explorer.tree.project_id().map(str::to_owned),
            self.problems.read(cx).open,
        );
        self.git
            .sync_inputs_and_clears(&self.state, &roots, window, cx);
        self.explorer.sync_crud_input(window, cx);
        let (palette, active_tab, collapsed, dirty_count, problem_count, bar_width, is_right) = {
            let st = self.state.read(cx);
            let dirty: usize = st.repositories.roots.iter().map(|r| r.changes.len()).sum();
            (
                st.palette(),
                st.editor_rail_tab,
                st.sidebar_collapsed,
                dirty.min(MAX_GIT_CHANGES),
                problem_badge_count(st),
                activity_bar_width(st),
                st.is_editor_side_bar_right(),
            )
        };
        let search_visible = !collapsed && !problems_open && active_tab == EditorRailTab::Search;
        if search_visible && !self.was_search_visible {
            self.search.focus_input(window, cx);
        }
        self.was_search_visible = search_visible;
        let view = (!collapsed).then(|| {
            if problems_open {
                return self.problems.clone().into_any_element();
            }
            match active_tab {
                EditorRailTab::Explorer => {
                    self.explorer
                        .render(self, self.explorer.focus.is_focused(window), palette, cx)
                }
                EditorRailTab::Search => self.search.render(
                    self.view_width(window, cx),
                    project_id.as_deref(),
                    palette,
                    window,
                    cx,
                ),
                EditorRailTab::Git => {
                    let v = self.git.render(self, palette, window, cx);
                    self.settle_list(window, cx);
                    v
                }
                EditorRailTab::PullRequest => {
                    render_pull_request_view(self.state.read(cx), &self.pull_request_files, palette)
                }
            }
        });
        h_flex()
            .key_context(SIDE_BAR_KEY_CONTEXT)
            .size_full()
            .when(is_right, |r| r.flex_row_reverse())
            .overflow_hidden()
            .rounded(px(8.0))
            .border_1()
            .border_color(palette.hairline)
            .bg(palette.card)
            .child(render_activity_bar(
                (!collapsed && !problems_open).then_some(active_tab),
                !collapsed && problems_open,
                dirty_count,
                problem_count,
                bar_width,
                palette,
                cx,
            ))
            .children(self.explorer.render_trash_question(palette, window, cx))
            .children(view.map(|view| {
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .when(is_right, |v| v.border_r_1())
                    .when(!is_right, |v| v.border_l_1())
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
    Some((st.active_project.as_ref()?.id.clone(), st.runtime.clone()))
}

pub(super) fn active_tab_project_resource(st: &WorkbenchState) -> Option<(String, ResourceRef)> {
    let (pid, resource) = st.active_editor_file()?;
    (!resource.is_untitled()).then(|| (pid.to_owned(), resource.clone()))
}

pub(super) fn active_tab_resource(st: &WorkbenchState) -> Option<ResourceRef> {
    let (pid, resource) = active_tab_project_resource(st)?;
    (pid == st.active_project.as_ref()?.id).then_some(resource)
}
