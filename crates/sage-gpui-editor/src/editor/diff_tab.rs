//! Virtualized per-file Git diff viewer tab supporting async `scoped_file_diff`,
//! `WorkbenchState` live observation, precomputed Unified & Split word-emphasis rows,
//! horizontal scroll, line copy/selection, contextual Git actions, and inline comments.

use std::collections::BTreeSet;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, KeyDownEvent, Role, Subscription, Task, Window,
    prelude::*,
};
use gpui_component::highlighter::HighlightTheme;
use gpui_component::{ActiveTheme as _, Theme, v_flex};
use sage_core::error::AppResult;
use sage_domain::editor::FileDiff;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_workbench_store::{CommittedChange, UiTheme};

pub(crate) use sage_gpui_core::actions::DIFF_EDITOR_KEY_CONTEXT;
pub use sage_gpui_core::actions::{NextChange, PreviousChange};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::{
    Comparison, EditorSideAt, EditorTab, EditorTabKind, WorkbenchState, short_oid,
};

use super::DiffPlace;
use super::code_options::{CodeOptions, shows_side_by_side};
use super::comment_box::comment_enter_subscription;
use super::diff_blocks::Undo;
use super::diff_inline::render_diff_path_line;
use super::diff_model::{MAX_DIFF_LINES, PreparedDiff};
use super::diff_render::{DiffListChrome, render_diff_body_with_line_height};
use super::diff_surface::{DiffHost, DiffSurface, NoteReader};
use super::line_comment::LineComment;
use super::path_bar::PathBar;
use super::rail_git_graph_rows::ref_name;
use super::rail_pull_request::thread_of_pull_request;
use super::review_bar::{ReviewedChat, reviewed_chat};
use sage_gpui_core::shell_shared::keybindings::DismissOverlay;
use sage_gpui_core::theme::{DarkThemePreset, SagePalette};
use sage_gpui_core::ui::copy_and_toast;
use sage_gpui_core::ui::toast;

pub(super) struct DiffTabView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) side: EditorSideAt,
    pub(super) tab_id: String,
    pub(super) project_id: String,
    pub(super) resource: ResourceRef,
    pub(super) path_bar: Entity<PathBar>,
    pub(super) scope: Option<GitDiffScope>,
    pub(super) diff: Option<Result<FileDiff, String>>,
    pub(super) shared_diff: Option<Arc<FileDiff>>,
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
    pub(super) in_unfinished_reviews: bool,
    pub(super) needs_reload: bool,
    pub(super) max_lines: usize,
    pub(super) prepare_gen: u64,
    pub(super) prepare_task: Option<Task<()>>,
    pub(super) last_revisions: (u64, u64),
    pub(super) last_settings_rev: u64,
    pub(super) last_palette_sig: (UiTheme, DarkThemePreset),
    pub(super) cached_options: CodeOptions,
    pub(super) reviewed: Option<ReviewedChat>,
    note_reader: Option<NoteReader>,
    pub(super) shows_saved_edits: bool,
    pub(super) code_theme: Arc<HighlightTheme>,
    pub(super) reload_count: u64,
    pub(super) diff_task: Option<Task<()>>,
    git_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

/// Git / save revisions and theme signature that trigger a reload or repaint.
pub(super) fn revisions(st: &WorkbenchState) -> (u64, u64) {
    (st.git_revision, st.editor_save_revision)
}

impl DiffTabView {
    #[expect(
        clippy::too_many_arguments,
        reason = "GPUI tab constructor matching EditorView side state"
    )]
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        side: EditorSideAt,
        tab_id: String,
        project_id: String,
        resource: ResourceRef,
        initial: DiffPlace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let surface = DiffSurface::new("Add a line comment for agent…", window, cx);
        let comment_sub = comment_enter_subscription(&surface, window, cx);
        let state_sub = cx.observe(&state, |this, state, cx| {
            this.handle_state_change(&state, cx);
        });
        let path_bar =
            cx.new(|_| PathBar::new(state.clone(), project_id.clone(), resource.clone()));
        let code_theme_sub = cx.observe_global::<Theme>(|this, cx| {
            this.handle_theme_change(cx);
        });
        let (
            last_revisions,
            last_settings_rev,
            last_palette_sig,
            cached_options,
            side_by_side_setting,
            shares_window,
            reviewed,
        ) = {
            let st = state.read(cx);
            let is_review = tab_id == EditorTab::REVIEW_ID;
            (
                revisions(st),
                st.editor_settings_revision,
                (st.theme, st.dark_preset),
                CodeOptions::read(&st.editor_settings, cx),
                shows_side_by_side(&st.editor_settings),
                st.has_two_editor_sides(),
                reviewed_chat(st).filter(|_| is_review),
            )
        };
        let mut this = Self {
            state,
            side,
            tab_id,
            project_id,
            resource,
            path_bar,
            scope: initial.scope,
            diff: None,
            shared_diff: None,
            focus: cx.focus_handle(),
            question_focus: cx.focus_handle(),
            changes_can_be_used_alone: false,
            file_can_be_discarded: false,
            confirm_undo: None,
            surface,
            busy: false,
            split_mode: initial.split_mode.unwrap_or(side_by_side_setting),
            shares_window,
            side_by_side_setting,
            in_unfinished_reviews: false,
            needs_reload: false,
            max_lines: MAX_DIFF_LINES,
            prepare_gen: 0,
            prepare_task: None,
            last_revisions,
            last_settings_rev,
            last_palette_sig,
            cached_options,
            reviewed,
            note_reader: None,
            shows_saved_edits: false,
            code_theme: cx.theme().highlight_theme.clone(),
            reload_count: 0,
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
            self.max_lines = MAX_DIFF_LINES;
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
        let split_mode = self.split_mode && !self.shares_window;
        let max_lines = self.max_lines;
        let open_folds = self.surface.open_folds.clone();
        self.reload_count = self.reload_count.saturating_add(1);
        let load_seq = self.reload_count;
        self.prepare_task = None;
        let generation = self.next_prepare_gen();
        self.busy = true;
        self.git_task = Some(cx.spawn(async move |this, cx| {
            let work = cx.background_spawn(async move {
                operation(&runtime)?;
                let loaded = load(&runtime);
                let (shared, prepared) =
                    PreparedDiff::prepare_loaded(&loaded.0, split_mode, max_lines, &open_folds);
                AppResult::Ok((loaded, shared, prepared))
            });
            let outcome = work.await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.git_task = None;
                match outcome {
                    Ok((loaded, shared, prepared)) => {
                        let words = format!("{done} {}", view.resource.relative_path);
                        toast(&view.state, words, false, cx);
                        if view.reload_count == load_seq {
                            if view.prepare_gen == generation {
                                view.show_diff_with_prepared(loaded, shared, prepared, cx);
                            } else {
                                view.show_diff_with_prepared(loaded, shared, None, cx);
                                view.rebuild_prepared(cx);
                            }
                        }
                    }
                    Err(err) => {
                        let words = format!(
                            "Could not change the files in Git: {}",
                            err.public_message()
                        );
                        toast(&view.state, words, true, cx);
                        view.reload(cx);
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
}

impl DiffHost for DiffTabView {
    const IS_REVIEWED: bool = true;

    fn diff_surface(&self) -> &DiffSurface {
        &self.surface
    }

    fn diff_surface_mut(&mut self) -> &mut DiffSurface {
        &mut self.surface
    }

    fn workbench(&self) -> &Entity<WorkbenchState> {
        &self.state
    }

    fn note_reader(&self) -> Option<&NoteReader> {
        self.note_reader.as_ref()
    }

    fn open_fold(&mut self, first_line: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.surface.open_folds.insert(first_line);
        self.surface.selected_row = None;
        self.rebuild_prepared(cx);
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
        if std::mem::take(&mut self.needs_reload) {
            self.reload(cx);
        }
        self.follow_layout(cx);
        self.surface.focus_pending_comment(window, cx);
        self.note_reader = self.surface.comment.as_ref().and_then(|_| {
            let state = self.state.read(cx);
            let (number, branch) = self.pull_request(state)?;
            thread_of_pull_request(state, &self.project_id, number, branch)
        });
        let palette = self.state.read(cx).palette();
        let options = self.cached_options.clone();
        let load_more_bar = self.render_load_more_bar(palette, cx);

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
        let content = render_diff_body_with_line_height(
            self,
            cx.entity(),
            self.diff.as_ref(),
            empty_msg,
            chrome,
            f32::from(options.line_height),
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
            .children(load_more_bar)
    }
}
