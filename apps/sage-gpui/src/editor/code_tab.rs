//! Syntax-highlighted code editor tab backed by `gpui_component::input::Editor`.
//!
//! Emits local `CodeTabEvent::CursorChanged` to `EditorView` (zero `WorkbenchState::notify()`
//! storm on cursor movement). The text and its saved state live in the `CodeDocument` that both
//! sides share; cursor, scroll place and find box belong to this view.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Pixels, Subscription,
    Task, Window, div, prelude::*, px,
};
use gpui_component::input::{
    EditorState, GutterDecorationCollection, InputEvent, MoveDown, MovePageDown, MovePageUp,
    MoveUp, RangeDecorationCollection, Redo, Undo,
};
use gpui_component::v_flex;
use sage_domain::resource::ResourceRef;
use sage_editor::ABSENT_FINGERPRINT;

use crate::popover::bounds_tracker;
use crate::state::{ActiveOverlay, EditorSideAt, WorkbenchState};

use super::change_marks::MarkedChange;
use super::change_peek::ChangePeek;
use super::code_document::{CodeDocument, DocumentEvent};
use super::code_options::{
    CodeOptions, LargeFileProfile, MarksLaneCache, render_large_file_banner,
};
use super::code_tab_bar::{
    infer_language, render_code_body, render_conflict_banner, render_deleted_banner,
    render_revert_confirm_banner, sync_editor_settings_and_line,
};
use super::code_tab_find::FindWidget;
use super::code_tab_keys::{
    CODE_EDITOR_KEY_CONTEXT, CloseFindBar, FindInFile, FindNext, FindPrevious, GoToLine,
    GoToSymbol, ReplaceAllInFile, ReplaceInFile, SaveFile,
};
use super::code_tab_place::PlaceMemory;
use super::diff_tab::{NextChange, PreviousChange};
use super::file_options::{PickFileOption, format_line_ending_label};
use super::original_request::render_original_request;
use super::path_bar::PathBar;
use super::rail_search_model::SearchJumpTarget;
use super::symbols::lsp_bridge::{
    CodeTabStateSig, LspTabState, spawn_lsp_watcher, sync_editor_lsp_and_diagnostics, tab_state_sig,
};

pub(super) enum CodeTabEvent {
    CursorChanged,
    Focused,
}

pub(super) struct CodeTabView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) side: EditorSideAt,
    pub(super) document: Entity<CodeDocument>,
    pub(super) path_bar: Entity<PathBar>,
    pub(super) editor: Entity<EditorState>,
    pub(super) gutter_decorations: GutterDecorationCollection,
    pub(super) match_decorations: RangeDecorationCollection,
    pub(super) cursor_marks: RangeDecorationCollection,
    pub(super) cursor_marks_task: Option<Task<()>>,
    pub(super) find: Entity<FindWidget>,
    pub(super) language: &'static str,
    pub(super) last_cursor: (usize, usize),
    pub(super) changes: Vec<MarkedChange>,
    pub(super) peek: Option<ChangePeek>,
    pub(super) peek_focus: FocusHandle,
    pub(super) peek_task: Option<Task<()>>,
    pub(super) change_action: Option<Task<()>>,
    pub(super) body_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) applied_revisions: (u64, u64),
    pub(super) options: CodeOptions,
    pub(super) shown_load: u64,
    pub(super) synced_doc_revision: u64,
    pub(super) following_document: bool,
    pub(super) large_file: LargeFileProfile,
    pub(super) marks_cache: MarksLaneCache,
    pub(super) pending_jump: Option<SearchJumpTarget>,
    pub(super) place: PlaceMemory,
    pub(super) focus_editor_pending: bool,
    lsp: LspTabState,
    observed_state_sig: CodeTabStateSig,
    _subs: Vec<Subscription>,
}

impl EventEmitter<CodeTabEvent> for CodeTabView {}

impl CodeTabView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        side: EditorSideAt,
        document: Entity<CodeDocument>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tab_id, project_id, resource) = {
            let d = document.read(cx);
            (d.tab_id.clone(), d.project_id.clone(), d.resource.clone())
        };
        let language = infer_language(&resource.relative_path);
        let (options, settings_rev, observed_state_sig, rt_lsp) = {
            let s = state.read(cx);
            (
                CodeOptions::read(&s.editor_settings, cx),
                s.editor_settings_revision,
                tab_state_sig(s),
                s.runtime.clone(),
            )
        };
        let path_bar = cx.new(|_| PathBar::new(state.clone(), project_id, resource));
        let editor = cx.new(|cx| {
            let mut ed = EditorState::new(window, cx)
                .language(language)
                .searchable(false);
            options.apply(&mut ed, window, cx);
            ed
        });
        let (gutter_decorations, lsp, cursor_marks, match_decorations) =
            editor.update(cx, |ed, cx| {
                (
                    ed.create_gutter_decorations_collection(Vec::new(), cx),
                    LspTabState::new(ed, cx),
                    ed.create_range_decorations_collection(Vec::new(), cx),
                    ed.create_range_decorations_collection(Vec::new(), cx),
                )
            });
        let find = cx.new(|cx| FindWidget::new(state.clone(), editor.clone(), window, cx));
        spawn_lsp_watcher(rt_lsp, cx, |v, syms, cx| {
            if syms {
                v.in_document(cx, |d, cx| {
                    d.lsp.activate_if_needed(&d.text.0, d.large_file.plain_text);
                    d.read_symbols(cx);
                });
            }
            v.sync_lsp_and_diagnostics(cx);
            cx.notify();
        });
        let focus_handle = editor.read(cx).focus_handle(cx);
        let subs = vec![
            cx.subscribe(&editor, |this, ed, ev: &InputEvent, cx| {
                if !matches!(ev, InputEvent::Change)
                    || this.has_old_text(cx)
                    || this.following_document
                {
                    return;
                }
                let (text, view) = (ed.read(cx).text().clone(), cx.weak_entity());
                this.document.update(cx, |d, cx| d.edit(text, view, cx));
                this.match_decorations.set(Vec::new(), cx);
                cx.notify();
            }),
            cx.subscribe_in(
                &document,
                window,
                |this, _, ev: &DocumentEvent, w, cx| match ev {
                    DocumentEvent::Edited {
                        source_view,
                        revision,
                    } if *source_view == cx.entity_id() => {
                        this.synced_doc_revision = *revision;
                    }
                    DocumentEvent::Edited { revision, .. } => {
                        this.follow_document(*revision, w, cx)
                    }
                    DocumentEvent::GutterChanged => this.apply_gutter_decorations(cx),
                    DocumentEvent::SavedAs(_) => {}
                },
            ),
            cx.observe(&document, |this, _, cx| {
                this.show_symbol(cx);
                cx.notify();
            }),
            cx.on_focus_in(&focus_handle, window, |_, _, cx| {
                cx.emit(CodeTabEvent::Focused)
            }),
            cx.observe(&editor, Self::sync_cursor_position),
            cx.observe(&state, |this, st, cx| {
                let sig = tab_state_sig(st.read(cx));
                if std::mem::replace(&mut this.observed_state_sig, sig) != sig {
                    cx.notify();
                }
            }),
        ];
        let mut view = Self {
            state: state.clone(),
            side,
            document,
            path_bar,
            editor,
            gutter_decorations,
            match_decorations,
            cursor_marks,
            cursor_marks_task: None,
            find,
            language,
            last_cursor: (1, 1),
            changes: Vec::new(),
            peek: None,
            peek_focus: cx.focus_handle(),
            peek_task: None,
            change_action: None,
            body_bounds: Rc::default(),
            applied_revisions: (settings_rev, 0),
            options,
            shown_load: 0,
            synced_doc_revision: 0,
            following_document: false,
            large_file: LargeFileProfile::default(),
            marks_cache: MarksLaneCache::default(),
            pending_jump: None,
            place: PlaceMemory::of_tab(side, &tab_id, state.read(cx)),
            focus_editor_pending: false,
            lsp,
            observed_state_sig,
            _subs: subs,
        };
        view.show_symbol(cx);
        view.sync_lsp_and_diagnostics(cx);
        view
    }

    pub(super) fn sync_lsp_and_diagnostics(&mut self, cx: &mut Context<Self>) {
        let (t, g, p) = {
            let d = self.document.read(cx);
            (d.lsp.target(), d.lsp_gen.clone(), d.large_file.plain_text)
        };
        sync_editor_lsp_and_diagnostics(&self.editor, &mut self.lsp, t, &g, p, &self.state, cx);
    }

    pub(super) fn follow_moved_file(
        &mut self,
        pid: &str,
        to: &ResourceRef,
        cx: &mut Context<Self>,
    ) {
        self.language = if !self.large_file.plain_text {
            self.document.read(cx).language()
        } else {
            "text"
        };
        self.editor
            .update(cx, |ed, cx| ed.set_highlighter(self.language, cx));
        self.path_bar = cx.new(|_| PathBar::new(self.state.clone(), pid.to_owned(), to.clone()));
        self.show_symbol(cx);
        cx.notify();
    }

    pub(super) fn text_len(&self, cx: &App) -> usize {
        self.editor.read(cx).text().len()
    }

    pub(super) fn drop_syntax_tree(&self, cx: &mut Context<Self>) {
        let lang = if !self.large_file.plain_text {
            self.language
        } else {
            "text"
        };
        self.editor.update(cx, |ed, cx| {
            if ed.display_map().folded_ranges().is_empty() {
                ed.set_highlighter(lang, cx);
            }
        });
    }
    pub(super) const fn language(&self) -> &'static str {
        self.language
    }
    pub(super) fn line_ending_label(&self, cx: &App) -> &'static str {
        format_line_ending_label(&self.document.read(cx).doc_line_ending)
    }
    pub(super) fn cursor_line_col(&self) -> (usize, usize) {
        self.last_cursor
    }
    pub(super) fn focus_editor(&mut self, cx: &mut Context<Self>) {
        self.focus_editor_pending = true;
        cx.notify();
    }
    pub(super) fn in_document(
        &self,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut CodeDocument, &mut Context<CodeDocument>),
    ) {
        self.document.update(cx, run);
    }
    pub(super) fn open_in_notch(&self, search: ActiveOverlay, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.show_overlay(search, cx));
    }

    fn on_close_find_bar(&mut self, _: &CloseFindBar, window: &mut Window, cx: &mut Context<Self>) {
        if self.cancel_undo(window, cx) || self.close_peek(window, cx) {
            return;
        }
        if self.find.read(cx).is_open() || self.document.read(cx).confirm_revert {
            self.in_document(cx, |d, cx| d.ask_to_revert(false, cx));
            self.find.update(cx, |f, cx| f.close(window, cx));
        } else {
            cx.propagate();
        }
    }
}

impl Render for CodeTabView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sync_editor_settings_and_line(self, window, cx);
        self.enforce_large_file_mode(window, cx);
        self.sync_lsp_and_diagnostics(cx);
        self.document
            .update(cx, |d, cx| d.sync_from_disk_on_git_change(cx));
        self.show_loaded_text(window, cx);
        let ready = {
            let d = self.document.read(cx);
            !d.loading && d.load_error.is_none()
        };
        self.run_pending_jump(ready, window, cx);
        if ready && std::mem::take(&mut self.focus_editor_pending) {
            self.editor.update(cx, |ed, cx| ed.focus(window, cx));
        }

        let palette = self.state.read(cx).palette();
        let doc = self.document.read(cx);
        let has_changes = doc.last_diff.as_ref().is_some_and(|d| !d.hunks.is_empty());
        let (line, column) = self.last_cursor;
        let banners = [
            doc.conflict.as_ref().map(|d| {
                render_conflict_banner(d.fingerprint == ABSENT_FINGERPRINT, doc.saving, palette, cx)
            }),
            (doc.is_deleted && doc.conflict.is_none()).then(|| render_deleted_banner(palette, cx)),
            doc.confirm_revert
                .then(|| render_revert_confirm_banner(palette, cx)),
            render_large_file_banner(self.large_file, palette),
        ];
        let body = render_code_body(self, palette, cx);
        let (marks, peek, orig) = (
            self.render_change_marks(cx),
            self.render_change_peek(palette, cx),
            render_original_request(&self.state, self.side, cx),
        );
        let can_replace = self.find.read(cx).can_replace_all(cx);

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .key_context(CODE_EDITOR_KEY_CONTEXT)
            .on_action(cx.listener(|this, _: &FindInFile, w, cx| this.open_find(false, w, cx)))
            .on_action(cx.listener(|this, _: &ReplaceInFile, w, cx| this.open_find(true, w, cx)))
            .on_action(cx.listener(|this, _: &FindNext, w, cx| this.step_find(true, w, cx)))
            .on_action(cx.listener(|this, _: &FindPrevious, w, cx| this.step_find(false, w, cx)))
            .when(can_replace, |tab| {
                tab.on_action(cx.listener(|this, _: &ReplaceAllInFile, w, cx| {
                    this.find.update(cx, |find, cx| find.replace_all(w, cx));
                }))
            })
            .on_action(cx.listener(|this, _: &GoToLine, _, cx| {
                this.open_in_notch(ActiveOverlay::GoToLine, cx)
            }))
            .on_action(cx.listener(|this, _: &GoToSymbol, _, cx| {
                this.open_in_notch(ActiveOverlay::GoToSymbol, cx)
            }))
            .on_action(cx.listener(|this, pick: &PickFileOption, _, cx| {
                this.open_in_notch(ActiveOverlay::FileOption(pick.0), cx)
            }))
            .on_action(
                cx.listener(|this, _: &SaveFile, _, cx| {
                    this.in_document(cx, CodeDocument::save_now)
                }),
            )
            .on_action(cx.listener(Self::on_close_find_bar))
            .on_action(cx.listener(|this, _: &NextChange, w, cx| this.step_change(true, w, cx)))
            .on_action(
                cx.listener(|this, _: &PreviousChange, w, cx| this.step_change(false, w, cx)),
            )
            .capture_action(cx.listener(Self::show_cursor_before::<MoveUp>))
            .capture_action(cx.listener(Self::show_cursor_before::<MoveDown>))
            .capture_action(cx.listener(Self::show_cursor_before::<MovePageUp>))
            .capture_action(cx.listener(Self::show_cursor_before::<MovePageDown>))
            .capture_action(cx.listener(Self::run_in_last_edited_view::<Undo>))
            .capture_action(cx.listener(Self::run_in_last_edited_view::<Redo>))
            .debug_selector(move || {
                let changes = if has_changes { "dirty" } else { "clean" };
                format!("code-tab-gutter-{changes}")
            })
            .child(
                div()
                    .debug_selector(move || format!("code-tab-cursor-{line}-{column}"))
                    .child(self.path_bar.clone()),
            )
            .children(banners.into_iter().flatten())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(bounds_tracker(self.body_bounds.clone()))
                    .child(body)
                    .children(marks)
                    .children(peek)
                    .child(
                        v_flex()
                            .absolute()
                            .top_0()
                            .right(px(28.0))
                            .left(px(12.0))
                            .items_end()
                            .gap_1()
                            .child(self.find.clone())
                            .children(orig),
                    ),
            )
    }
}
