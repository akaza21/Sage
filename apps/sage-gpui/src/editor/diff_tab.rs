//! Virtualized per-file Git diff viewer tab supporting async `scoped_file_diff`,
//! `WorkbenchState` live observation, precomputed Unified & Split word-emphasis rows,
//! horizontal scroll, line copy/selection, contextual Git actions, and inline comments.

use std::collections::BTreeSet;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, KeyDownEvent, Subscription, Task, Window,
    actions, prelude::*,
};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::{ActiveTheme as _, Theme, v_flex};
use sage_core::error::AppResult;
use sage_domain::editor::FileDiff;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;

use crate::runtime::BackendRuntime;
use crate::state::{EditorTab, WorkbenchState, short_oid};

use super::code_options::{CodeOptions, shows_side_by_side};
use super::diff_blocks::Undo;
use super::diff_inline::render_diff_path_line;
use super::diff_model::PreparedDiff;
use super::diff_render::{DiffListChrome, render_diff_body};
use super::diff_surface::{CommentDestination, DiffHost, DiffSurface, comment_enter_subscription};
use super::diff_syntax::DiffSyntax;
use super::git_rules::is_safe_discard;
use super::path_bar::PathBar;
use super::rail_git_graph_rows::ref_name;
use super::tab_strip::open_tab_for_project;
use crate::shell::DismissOverlay;
use crate::theme::SagePalette;
use crate::ui::copy_and_toast;
use crate::ui::toast;

const MAX_DIFF_LINES: usize = 2_000;
pub(crate) const DIFF_EDITOR_KEY_CONTEXT: &str = "DiffEditor";

actions!(sage_diff_editor, [NextChange, PreviousChange]);

pub(super) struct DiffTabView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) tab_id: String,
    pub(super) project_id: String,
    pub(super) resource: ResourceRef,
    pub(super) path_bar: Entity<PathBar>,
    pub(super) scope: Option<GitDiffScope>,
    pub(super) diff: Option<Result<FileDiff, String>>,
    pub(super) focus: FocusHandle,
    pub(super) question_focus: FocusHandle,
    pub(super) changes_can_be_used_alone: bool,
    pub(super) file_can_be_discarded: bool,
    pub(super) confirm_undo: Option<Undo>,
    pub(super) surface: DiffSurface,
    pub(super) busy: bool,
    pub(super) split_mode: bool,
    side_by_side_setting: bool,
    last_git_rev: u64,
    last_save_rev: u64,
    code_theme: Arc<HighlightTheme>,
    diff_task: Option<Task<()>>,
    git_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

/// Git / save revisions and theme signature that trigger a reload or repaint.
fn revisions(st: &WorkbenchState) -> (u64, u64) {
    (st.git_revision, st.editor_save_revision)
}

type LoadedDiff = (Result<FileDiff, String>, DiffSyntax);

fn load_diff(
    runtime: &BackendRuntime,
    project_id: &str,
    resource: &ResourceRef,
    scope: Option<GitDiffScope>,
    theme: &HighlightTheme,
) -> LoadedDiff {
    let diff = runtime
        .git_whole_file_diff(project_id, resource, scope)
        .map_err(|err| err.public_message());
    let syntax = diff.as_ref().map_or_else(
        |_| DiffSyntax::default(),
        |diff| DiffSyntax::of(diff, &resource.relative_path, theme),
    );
    (diff, syntax)
}

impl DiffTabView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        tab_id: String,
        project_id: String,
        resource: ResourceRef,
        initial_scope: Option<GitDiffScope>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let surface = DiffSurface::new("Add a line comment for agent…", window, cx);
        let comment_sub = comment_enter_subscription(&surface, window, cx);
        let (git_rev, save_rev) = revisions(state.read(cx));
        let state_sub = cx.observe(&state, |this, state, cx| {
            let (next_git, next_save) = revisions(state.read(cx));
            if next_git != this.last_git_rev || next_save != this.last_save_rev {
                this.last_git_rev = next_git;
                this.last_save_rev = next_save;
                if !matches!(this.scope, Some(GitDiffScope::Commit(_))) {
                    this.reload(cx);
                }
            }
            let side_by_side = shows_side_by_side(&state.read(cx).editor_settings);
            if std::mem::replace(&mut this.side_by_side_setting, side_by_side) != side_by_side
                && this.split_mode != side_by_side
            {
                this.toggle_side_by_side(cx);
            }
            cx.notify();
        });
        let path_bar =
            cx.new(|_| PathBar::new(state.clone(), project_id.clone(), resource.clone()));
        let code_theme_sub = cx.observe_global::<Theme>(|this, cx| {
            if this.code_theme != cx.theme().highlight_theme {
                this.reload(cx);
            }
        });
        let side_by_side_setting = shows_side_by_side(&state.read(cx).editor_settings);
        let mut this = Self {
            state,
            tab_id,
            project_id,
            resource,
            path_bar,
            scope: initial_scope,
            diff: None,
            focus: cx.focus_handle(),
            question_focus: cx.focus_handle(),
            changes_can_be_used_alone: false,
            file_can_be_discarded: false,
            confirm_undo: None,
            surface,
            busy: false,
            split_mode: side_by_side_setting,
            side_by_side_setting,
            last_git_rev: git_rev,
            last_save_rev: save_rev,
            code_theme: cx.theme().highlight_theme.clone(),
            diff_task: None,
            git_task: None,
            _subs: vec![comment_sub, state_sub, code_theme_sub],
        };
        this.reload(cx);
        this
    }

    pub(super) fn set_scope(&mut self, scope: Option<GitDiffScope>, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.confirm_undo = None;
            self.surface.open_folds = BTreeSet::new();
            self.surface.reset_interaction();
            self.reload(cx);
        }
    }

    pub(super) fn toggle_side_by_side(&mut self, cx: &mut Context<Self>) {
        self.split_mode = !self.split_mode;
        self.surface.reset_interaction();
        self.rebuild_prepared();
        cx.notify();
    }

    pub(super) fn rebuild_prepared(&mut self) {
        let diff = self.diff.as_ref().and_then(|diff| diff.as_ref().ok());
        let diff = diff.filter(|diff| !diff.binary && !diff.hunks.is_empty());
        let build = |open_folds: &BTreeSet<u32>| {
            diff.map(|diff| {
                PreparedDiff::build_folded(diff, self.split_mode, MAX_DIFF_LINES, open_folds)
            })
        };
        let mut prepared = build(&self.surface.open_folds);
        let comment = self.surface.comment.as_ref();
        if let Some(fold) = comment
            .zip(prepared.as_ref())
            .and_then(|(c, p)| c.hidden_in(p))
        {
            self.surface.open_folds.insert(fold);
            prepared = build(&self.surface.open_folds);
        }
        self.surface.set_prepared(prepared);
    }

    fn copy_selected_row(&self, cx: &mut Context<Self>) {
        let text = self.surface.selected_row.and_then(|idx| {
            self.surface
                .prepared
                .as_ref()
                .and_then(|p| p.row_raw_text(idx))
        });
        if let Some(text) = text {
            copy_and_toast(&self.state, text, "Copied diff line to clipboard.", cx);
        }
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        let pid = self.project_id.clone();
        let runtime = self.state.read(cx).runtime.clone();
        let resource = self.resource.clone();
        let scope = self.scope.clone();
        self.code_theme = cx.theme().highlight_theme.clone();
        let theme = self.code_theme.clone();
        self.diff_task = Some(cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { load_diff(&runtime, &pid, &resource, scope, &theme) })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.show_diff(result, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show_diff(&mut self, (diff, syntax): LoadedDiff, cx: &App) {
        self.diff_task = None;
        let old = self.diff.take().and_then(Result::ok);
        self.surface.follow_comment(old, diff.as_ref().ok());
        self.diff = Some(diff);
        self.surface.syntax = syntax;
        let is_committed = self.is_committed();
        let change = self
            .state
            .read(cx)
            .repositories
            .roots
            .iter()
            .flat_map(|root| &root.changes)
            .find(|change| !is_committed && change.resource == self.resource);
        self.file_can_be_discarded = change.is_some_and(is_safe_discard);
        self.changes_can_be_used_alone = change.is_some_and(|change| match self.scope {
            Some(GitDiffScope::Staged) => change.index_status == "modified",
            _ => change.worktree_status == "modified",
        });
        self.rebuild_prepared();
    }

    pub(super) fn mutate_git(&mut self, stage: bool, cx: &mut Context<Self>) {
        let (pid, resource) = (self.project_id.clone(), self.resource.clone());
        let done = if stage { "Staged" } else { "Unstaged" };
        self.run_git(done, cx, move |runtime| {
            if stage {
                runtime.git_stage(&pid, &resource)
            } else {
                runtime.git_unstage(&pid, &resource)
            }
        });
    }

    pub(super) fn run_git(
        &mut self,
        done: &'static str,
        cx: &mut Context<Self>,
        operation: impl FnOnce(&BackendRuntime) -> AppResult<()> + Send + 'static,
    ) {
        if self.busy {
            return;
        }
        let pid = self.project_id.clone();
        let runtime = self.state.read(cx).runtime.clone();
        let resource = self.resource.clone();
        let scope = self.scope.clone();
        let theme = self.code_theme.clone();
        self.busy = true;
        self.git_task = Some(cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    operation(&runtime).map_err(|e| e.public_message())?;
                    Ok::<_, String>(load_diff(&runtime, &pid, &resource, scope, &theme))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.git_task = None;
                match outcome {
                    Ok(diff_res) => {
                        let rel = view.resource.relative_path.clone();
                        view.state.update(cx, |st, cx| {
                            st.push_toast(format!("{done} {rel}"), false);
                            cx.notify();
                        });
                        view.show_diff(diff_res, cx);
                    }
                    Err(err) => toast(&view.state, format!("Git action failed: {err}"), true, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn is_unfinished(&self, cx: &App) -> bool {
        self.busy || self.has_unsent_comment(cx)
    }

    pub(super) fn has_unsent_comment(&self, cx: &App) -> bool {
        !self.surface.comment_input.read(cx).value().is_empty()
    }

    pub(super) fn is_committed(&self) -> bool {
        self.scope.as_ref().is_some_and(GitDiffScope::is_committed)
    }

    pub(super) fn is_review(&self) -> bool {
        self.tab_id == EditorTab::REVIEW_ID
    }

    pub(super) fn open_file(&mut self, cx: &mut Context<Self>) {
        open_tab_for_project(
            &self.state,
            self.project_id.clone(),
            self.resource.clone(),
            false,
            cx,
        );
    }
}

impl DiffHost for DiffTabView {
    fn diff_surface(&self) -> &DiffSurface {
        &self.surface
    }

    fn diff_surface_mut(&mut self) -> &mut DiffSurface {
        &mut self.surface
    }

    fn workbench(&self) -> &Entity<WorkbenchState> {
        &self.state
    }

    fn comment_destination(&self) -> CommentDestination {
        CommentDestination::ReviewChat
    }

    fn open_fold(&mut self, first_line: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.surface.open_folds.insert(first_line);
        self.surface.selected_row = None;
        self.rebuild_prepared();
        cx.notify();
    }

    fn change_buttons(
        &self,
        change: usize,
        ent: &Entity<Self>,
        palette: SagePalette,
    ) -> Option<AnyElement> {
        self.render_change_buttons(change, ent, palette)
    }

    fn comment_path(&self, cx: &App) -> String {
        let path = self
            .state
            .read(cx)
            .agent_comment_path(&self.project_id, &self.resource);
        match &self.scope {
            Some(GitDiffScope::Commit(oid)) => format!("{path} (commit {})", short_oid(oid)),
            Some(GitDiffScope::SinceBase { base, .. }) => {
                format!("{path} (compared with {})", ref_name(base))
            }
            _ => path,
        }
    }

    fn comment_label(&self, cx: &App) -> String {
        self.state
            .read(cx)
            .disambiguated_tab_title(&self.resource, false)
    }
}

impl Render for DiffTabView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.surface.focus_pending_comment(window, cx);
        let state = self.state.read(cx);
        let palette = state.palette();
        let options = CodeOptions::read(&state.editor_settings, cx);

        let empty_msg = match &self.scope {
            Some(GitDiffScope::Staged) => "No staged diff hunks for this file.",
            Some(GitDiffScope::Unstaged) => "No unstaged diff hunks for this file.",
            Some(GitDiffScope::Commit(_)) => "The text of this file did not change in this commit.",
            Some(GitDiffScope::SinceBase { .. }) => {
                "The text of this file did not change, or the base branch already has the change."
            }
            None => "No working-tree diff hunks for this file.",
        };
        let chrome = DiffListChrome {
            hscroll_id: format!("diff-hscroll-{}", self.tab_id).into(),
            bg: Some(palette.card),
            code_px: options.font_size,
            bottom_pad: 0.0,
        };
        let content = render_diff_body(
            self,
            cx.entity(),
            self.diff.as_ref(),
            empty_msg,
            chrome,
            palette,
            options.font_family,
        );

        v_flex()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .key_context(DIFF_EDITOR_KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &NextChange, _, cx| this.step_change(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousChange, _, cx| this.step_change(false, cx)))
            .on_action(cx.listener(|this, _: &DismissOverlay, window, cx| {
                this.close_question(window, cx);
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let copy_mod = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;
                if copy_mod && ev.keystroke.key.eq_ignore_ascii_case("c") {
                    this.copy_selected_row(cx);
                }
            }))
            .child(render_diff_path_line(self, palette, cx))
            .children(self.render_undo_question(palette, cx))
            .child(content)
    }
}
