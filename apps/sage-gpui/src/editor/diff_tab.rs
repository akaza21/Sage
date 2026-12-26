//! Virtualized per-file Git diff viewer tab supporting async `scoped_file_diff`,
//! `WorkbenchState` live observation, precomputed Unified & Split word-emphasis rows,
//! horizontal scroll, line copy/selection, contextual Git actions, and inline comments.

use std::collections::BTreeSet;
use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FocusHandle, KeyDownEvent, Role,
    Subscription, Task, Window, actions, prelude::*,
};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::{ActiveTheme as _, Theme, v_flex};
use sage_core::error::AppResult;
use sage_domain::editor::FileDiff;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_workbench_store::CommittedChange;

use crate::runtime::BackendRuntime;
use crate::state::{Comparison, EditorTab, EditorTabKind, WorkbenchState, short_oid};

use super::code_options::{CodeOptions, shows_side_by_side};
use super::comment_box::comment_enter_subscription;
use super::diff_blocks::Undo;
use super::diff_inline::render_diff_path_line;
use super::diff_render::{DiffListChrome, render_diff_body};
use super::diff_surface::{CommentDestination, DiffHost, DiffSurface, NoteReader};
use super::diff_syntax::{LoadedDiff, load_diff};
use super::git_rules::is_safe_discard;
use super::line_comment::LineComment;
use super::path_bar::PathBar;
use super::rail_git_graph_rows::ref_name;
use super::rail_pull_request::thread_of_pull_request;
use super::review_bar::{ReviewedChat, reviewed_chat};
use crate::shell::DismissOverlay;
use crate::theme::SagePalette;
use crate::ui::copy_and_toast;
use crate::ui::toast;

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
    pub(super) shares_window: bool,
    pub(super) side_by_side_setting: bool,
    last_revisions: (u64, u64),
    reviewed: Option<ReviewedChat>,
    note_reader: Option<NoteReader>,
    pub(super) shows_saved_edits: bool,
    code_theme: Arc<HighlightTheme>,
    diff_task: Option<Task<()>>,
    git_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

/// Git / save revisions and theme signature that trigger a reload or repaint.
fn revisions(st: &WorkbenchState) -> (u64, u64) {
    (st.git_revision, st.editor_save_revision)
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
        let last_revisions = revisions(state.read(cx));
        let state_sub = cx.observe(&state, |this, state, cx| {
            let revisions = revisions(state.read(cx));
            let shown = this.reviewed.as_ref();
            let reviewed = reviewed_chat(state.read(cx))
                .filter(|next| shown.is_some_and(|shown| shown.0 == next.0))
                .or_else(|| shown.cloned());
            if revisions != this.last_revisions || reviewed != this.reviewed {
                this.last_revisions = revisions;
                this.reviewed = reviewed;
                if !matches!(this.scope, Some(GitDiffScope::Commit(_))) {
                    this.reload(cx);
                }
            }
            this.follow_layout(cx);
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
        let shares_window = state.read(cx).has_two_editor_sides();
        let is_review = tab_id == EditorTab::REVIEW_ID;
        let reviewed = reviewed_chat(state.read(cx)).filter(|_| is_review);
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
            shares_window,
            side_by_side_setting,
            last_revisions,
            reviewed,
            note_reader: None,
            shows_saved_edits: false,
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

    fn copy_selected_row(&self, cx: &mut Context<Self>) {
        let row = self
            .surface
            .selected_row
            .zip(self.surface.prepared.as_ref());
        if let Some(text) = row.and_then(|(index, prepared)| prepared.row_raw_text(index)) {
            copy_and_toast(&self.state, text, "Copied diff line to clipboard.", cx);
        }
    }

    fn diff_loader(&self) -> impl FnOnce(&BackendRuntime) -> LoadedDiff + Send + use<> {
        let (project_id, resource) = (self.project_id.clone(), self.resource.clone());
        let (scope, reviewed) = (self.scope.clone(), self.reviewed.clone());
        let theme = self.code_theme.clone();
        move |runtime| load_diff(runtime, &project_id, &resource, scope, reviewed, &theme)
    }

    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.code_theme = cx.theme().highlight_theme.clone();
        let (load, runtime) = (self.diff_loader(), self.state.read(cx).runtime.clone());
        self.diff_task = Some(cx.spawn(async move |this, cx| {
            let loaded = cx.background_spawn(async move { load(&runtime) }).await;
            let _ = this.update(cx, |view, cx| {
                view.show_diff(loaded, cx);
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn show_diff(&mut self, (diff, syntax, is_saved): LoadedDiff, cx: &App) {
        self.diff_task = None;
        let old = self.diff.take().and_then(Result::ok);
        self.surface.follow_comment(old, diff.as_ref().ok());
        self.diff = Some(diff);
        self.surface.syntax = syntax;
        self.shows_saved_edits = is_saved;
        let shows_git_changes = self.shows_git_changes() && !is_saved;
        let roots = self.state.read(cx).repositories.roots.iter();
        let change = roots
            .flat_map(|root| &root.changes)
            .find(|change| shows_git_changes && change.resource == self.resource);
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
        let (load, runtime) = (self.diff_loader(), self.state.read(cx).runtime.clone());
        self.busy = true;
        self.git_task = Some(cx.spawn(async move |this, cx| {
            let work = cx.background_spawn(async move {
                operation(&runtime)?;
                AppResult::Ok(load(&runtime))
            });
            let outcome = work.await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.git_task = None;
                match outcome {
                    Ok(loaded) => {
                        let words = format!("{done} {}", view.resource.relative_path);
                        toast(&view.state, words, false, cx);
                        view.show_diff(loaded, cx);
                    }
                    Err(err) => {
                        let words = format!("Git action failed: {}", err.public_message());
                        toast(&view.state, words, true, cx);
                    }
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

    pub(super) fn add_comment_of(
        &mut self,
        other: &Entity<Self>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let other = &other.read(cx).surface;
        let text = other.comment_input.read(cx).value();
        let line = other.comment.as_ref().map(LineComment::lines);
        self.surface.comment_input.update(cx, |input, cx| {
            let text = match line {
                Some(line) => format!("{} Line {line}: {text}", input.value()),
                None => format!("{} {text}", input.value()),
            };
            input.set_value(text, window, cx);
        });
    }

    fn pull_request<'a>(&self, state: &'a WorkbenchState) -> Option<(u64, &'a str)> {
        let tab = state.editor_tabs.iter().find(|tab| tab.id == self.tab_id)?;
        match &tab.kind {
            EditorTabKind::Diff {
                compared:
                    Some(Comparison::Committed(CommittedChange::PullRequest { number, head, .. })),
                ..
            } => Some((*number, ref_name(head))),
            _ => None,
        }
    }

    pub(super) fn is_review(&self) -> bool {
        self.tab_id == EditorTab::REVIEW_ID
    }

    pub(super) fn open_file(&mut self, cx: &mut Context<Self>) {
        let (project_id, resource) = (self.project_id.clone(), self.resource.clone());
        self.state.update(cx, |state, cx| {
            state.open_file_tab_for_project(project_id, resource, cx);
        });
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

    fn note_reader(&self) -> Option<&NoteReader> {
        self.note_reader.as_ref()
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
        let state = self.state.read(cx);
        let path = state.agent_comment_path(&self.project_id, &self.resource);
        match &self.scope {
            Some(GitDiffScope::Commit(oid)) => format!("{path} (commit {})", short_oid(oid)),
            Some(GitDiffScope::SinceBase { base, .. }) => {
                let of = self.pull_request(state);
                let of = of.map(|(number, _)| format!("pull request #{number}, "));
                let of = of.unwrap_or_default();
                format!("{path} ({of}compared with {})", ref_name(base))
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
        self.note_reader = self.surface.comment.as_ref().and_then(|_| {
            let state = self.state.read(cx);
            let (number, branch) = self.pull_request(state)?;
            thread_of_pull_request(state, &self.project_id, number, branch)
        });
        let state = self.state.read(cx);
        let palette = state.palette();
        let options = CodeOptions::read(&state.editor_settings, cx);

        let empty_msg = match &self.scope {
            Some(GitDiffScope::Staged) => "No staged diff hunks for this file.",
            Some(GitDiffScope::Unstaged) => "No unstaged diff hunks for this file.",
            Some(GitDiffScope::Commit(_)) => "The text of this file did not change in this commit.",
            Some(GitDiffScope::File(_)) => "Both files have the same text.",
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
            .id("diff-tab")
            .role(Role::Document)
            .aria_label(format!("Changes in {}", self.comment_label(cx)))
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
