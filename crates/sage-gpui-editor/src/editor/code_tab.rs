//! Syntax-highlighted code editor tab backed by `gpui_component::input::Editor`.
//!
//! Emits local `CodeTabEvent::CursorChanged` to `EditorView` (zero `WorkbenchState::notify()`
//! storm on cursor movement). The text and its saved state live in the `CodeDocument` that both
//! sides share; cursor, scroll place and find box belong to this view.

use std::cell::Cell;
use std::rc::Rc;

use super::symbols::lsp_bridge::{
    CodeTabStateSig, LspTabState, spawn_lsp_watcher, sync_editor_lsp_and_diagnostics, tab_state_sig,
};
use gpui::{
    Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable as _, Pixels, Subscription, Task,
    Window, div, prelude::*, px,
};
use gpui_component::input::{
    EditorState, GutterDecorationCollection, InputEvent, RangeDecorationCollection, Redo, Undo,
};
use gpui_component::v_flex;
use sage_gpui_core::popover::bounds_tracker;
use sage_gpui_core::state::{EditorSideAt, WorkbenchState};

use super::change_marks::MarkedChange;
use super::change_peek::ChangePeek;
use super::code_document::{CodeDocument, DocumentEvent};
use super::code_options::{CodeOptions, LargeFileProfile, MarksLaneCache};
use super::code_tab_bar::{
    gutter_selector, render_banners, render_code_body, sync_editor_settings_and_line, sync_readonly,
};
use super::code_tab_find::FindWidget;
use super::code_tab_keys::CODE_EDITOR_KEY_CONTEXT;
use super::code_tab_place::PlaceMemory;
use super::code_tab_state::{
    CodeTabActions, CodeTabCommand, HistoryUpdate, LiveHistoryOp, apply_parked_to_editor,
    bind_code_tab_actions, schedule_history_fallback,
};
use super::markdown_preview::MarkdownPreviewState;
use super::original_request::render_original_request;
use super::path_bar::PathBar;
use super::rail_search_model::SearchJumpTarget;
use super::slots::EditorDiagramRender;

pub(super) enum CodeTabEvent {
    CursorChanged,
    Focused,
    ExitMarkdownPreview,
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
    pub(super) changes_revision: u64,
    pub(super) peek: Option<ChangePeek>,
    pub(super) peek_focus: FocusHandle,
    pub(super) peek_task: Option<Task<()>>,
    pub(super) change_action: Option<Task<()>>,
    pub(super) body_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) applied_revisions: (u64, u64, bool),
    pub(super) options: CodeOptions,
    pub(super) shown_load: u64,
    pub(super) synced_doc_revision: u64,
    pub(super) following_document: bool,
    pub(super) large_file: LargeFileProfile,
    pub(super) marks_cache: MarksLaneCache,
    pub(super) pending_jump: Option<SearchJumpTarget>,
    pub(super) place: PlaceMemory,
    pub(super) focus_editor_pending: bool,
    pub(super) md_preview: MarkdownPreviewState,
    pending_live_history_op: Rc<Cell<Option<LiveHistoryOp>>>,
    lsp: LspTabState,
    pub(super) applied_readonly: Option<(bool, u64, u64)>,
    observed_state_sig: CodeTabStateSig,
    _lsp_watcher: Task<()>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<CodeTabEvent> for CodeTabView {}

impl CodeTabView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        side: EditorSideAt,
        document: Entity<CodeDocument>,
        md_preview: (bool, Option<EditorDiagramRender>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (tab_id, project_id, resource) = {
            let d = document.read(cx);
            (d.tab_id.clone(), d.project_id.clone(), d.resource.clone())
        };
        let language = super::code_tab_bar::infer_language(&resource.relative_path);
        let (options, settings_rev, observed_state_sig, rt_lsp) = {
            let s = state.read(cx);
            (
                CodeOptions::read(&s.editor_settings, cx),
                s.editor_settings_revision,
                tab_state_sig(s, &tab_id),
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
        let lsp_watcher = spawn_lsp_watcher(rt_lsp, cx, Self::on_lsp_watcher_event);
        let focus_handle = editor.read(cx).focus_handle(cx);
        let pending_op = Rc::new(Cell::new(None));
        let pending_for_sub = pending_op.clone();
        let subs = vec![
            cx.subscribe(&editor, move |this, ed, ev: &InputEvent, cx| {
                if !matches!(ev, InputEvent::Change)
                    || this.has_old_text(cx)
                    || this.following_document
                    || this.is_read_only(cx)
                {
                    pending_for_sub.set(None);
                    return;
                }
                let history = match pending_for_sub.take() {
                    Some(op) => HistoryUpdate::Live(op),
                    None => HistoryUpdate::Record,
                };
                let (text, view) = (ed.read(cx).text().clone(), cx.weak_entity());
                this.document
                    .update(cx, |d, cx| d.edit(text, view, history, cx));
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
                        this.large_file = this.document.read(cx).large_file;
                    }
                    DocumentEvent::Edited { revision, .. } => {
                        this.follow_document(*revision, w, cx)
                    }
                    DocumentEvent::GutterChanged => {
                        this.changes_revision = this.changes_revision.wrapping_add(1);
                        this.apply_gutter_decorations(cx);
                    }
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
                let sig = tab_state_sig(st.read(cx), &this.document.read(cx).tab_id);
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
            changes_revision: 0,
            peek: None,
            peek_focus: cx.focus_handle(),
            peek_task: None,
            change_action: None,
            body_bounds: Rc::default(),
            applied_revisions: (settings_rev, 0, false),
            options,
            shown_load: 0,
            synced_doc_revision: 0,
            following_document: false,
            large_file: LargeFileProfile::default(),
            marks_cache: MarksLaneCache::default(),
            pending_jump: None,
            place: PlaceMemory::of_tab(side, &tab_id, state.read(cx)),
            focus_editor_pending: false,
            md_preview: MarkdownPreviewState::new(md_preview.0, md_preview.1),
            pending_live_history_op: pending_op,
            lsp,
            applied_readonly: None,
            observed_state_sig,
            _lsp_watcher: lsp_watcher,
            _subs: subs,
        };
        view.show_symbol(cx);
        view.sync_lsp_and_diagnostics(cx);
        view
    }

    pub(super) fn on_lsp_watcher_event(
        &mut self,
        syms: bool,
        started: &[sage_lsp::ServerKey],
        stopped: &[sage_lsp::ServerKey],
        cx: &mut Context<Self>,
    ) {
        self.in_document(cx, |d, cx| {
            for key in stopped {
                d.lsp.on_server_stopped(key);
            }
            if syms {
                let mode = sage_gpui_core::runtime::LspRuntime::mode_from_editor_settings(
                    &d.state.read(cx).editor_settings,
                );
                d.lsp
                    .on_server_started(started, &d.text.0, d.large_file.plain_text, mode);
                d.read_symbols(cx);
            }
        });
        self.sync_lsp_and_diagnostics(cx);
        cx.notify();
    }

    pub(super) fn sync_lsp_and_diagnostics(&mut self, cx: &mut Context<Self>) {
        let d = self.document.read(cx);
        let target = d.lsp.target().map(|target| (target, d.lsp.sync()));
        let (generation, plain) = (d.lsp_gen.clone(), d.large_file.plain_text);
        sync_editor_lsp_and_diagnostics(
            &self.editor,
            &mut self.lsp,
            target,
            &generation,
            plain,
            (self.shown_load, self.synced_doc_revision),
            &self.state,
            cx,
        );
    }

    pub(super) fn in_document(
        &self,
        cx: &mut Context<Self>,
        run: impl FnOnce(&mut CodeDocument, &mut Context<CodeDocument>),
    ) {
        self.document.update(cx, run);
    }

    fn handle_history_action(
        &mut self,
        op: LiveHistoryOp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editor.focus_handle(cx).is_focused(window) {
            return;
        }
        let fwd = {
            let (doc, st) = (self.document.read(cx), self.state.read(cx));
            doc.last_edited_in.upgrade().is_some_and(|v| {
                v.entity_id() != cx.entity_id()
                    && st.is_editor_tab_drawn(self.side.other(), &doc.tab_id)
            })
        };
        if fwd {
            return match op {
                LiveHistoryOp::Undo => self.run_in_last_edited_view(&Undo, window, cx),
                LiveHistoryOp::Redo => self.run_in_last_edited_view(&Redo, window, cx),
            };
        }
        if self.has_old_text(cx) || self.document.read(cx).read_only {
            cx.stop_propagation();
            return;
        }
        let pending = self.pending_live_history_op.clone();
        schedule_history_fallback(&self.editor, pending, op, window, cx, |this, op, w, cx| {
            let step = this
                .document
                .update(cx, |d, _| d.undo_history.apply_step(op, &d.text.0));
            let Some((next_rope, cursor)) = step else {
                return;
            };
            let scroll = this.editor.read(cx).scroll_y_f64();
            this.following_document = true;
            apply_parked_to_editor(&this.editor, &next_rope, cursor, scroll, w, cx);
            this.following_document = false;
            let view = cx.weak_entity();
            this.document
                .update(cx, |d, cx| d.edit(next_rope, view, HistoryUpdate::None, cx));
            this.match_decorations.set(Vec::new(), cx);
            cx.notify();
        });
    }
}

impl CodeTabActions for CodeTabView {
    fn on_cmd(&mut self, cmd: CodeTabCommand, w: &mut Window, cx: &mut Context<Self>) {
        use CodeTabCommand as C;
        match cmd {
            C::Find(replace) => self.open_find(replace && !self.is_read_only(cx), w, cx),
            C::StepFind(fwd) => self.step_find(fwd, w, cx),
            C::ReplaceAll => self.find.update(cx, |f, cx| f.replace_all(w, cx)),
            C::Notch(ov) => self.state.update(cx, |s, cx| s.show_overlay(ov, cx)),
            C::Save => self.in_document(cx, CodeDocument::save_now),
            C::Close if self.cancel_undo(w, cx) || self.close_peek(w, cx) => {}
            C::Close if self.find.read(cx).is_open() || self.document.read(cx).confirm_revert => {
                self.in_document(cx, |d, cx| d.ask_to_revert(false, cx));
                self.find.update(cx, |f, cx| f.close(w, cx));
            }
            C::Close => cx.propagate(),
            C::StepChange(fwd) => self.step_change(fwd, w, cx),
            C::MoveCursor => self.show_cursor_before(&(), w, cx),
            C::Copy => self.copy_unbroken(cx),
            C::History(op) => self.handle_history_action(op, w, cx),
        }
    }
}

impl Render for CodeTabView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.enforce_large_file_mode(window, cx);
        sync_editor_settings_and_line(self, window, cx);
        self.document
            .update(cx, |d, cx| d.sync_from_disk_on_git_change(cx));
        self.show_loaded_text(window, cx);
        self.sync_lsp_and_diagnostics(cx);
        sync_readonly(self, cx);
        let ready = {
            let d = self.document.read(cx);
            !d.loading && d.load_error.is_none()
        };
        self.run_pending_jump(ready, window, cx);
        if ready && std::mem::take(&mut self.focus_editor_pending) {
            self.editor.update(cx, |ed, cx| ed.focus(window, cx));
        }

        let palette = self.state.read(cx).palette();
        let (line, column) = self.last_cursor;
        let can_replace = !self.is_read_only(cx) && self.find.read(cx).can_replace_all(cx);
        let selector = gutter_selector(self, cx);
        let root = v_flex()
            .size_full()
            .relative()
            .overflow_hidden()
            .key_context(CODE_EDITOR_KEY_CONTEXT);
        bind_code_tab_actions(root, can_replace, cx)
            .debug_selector(move || selector.into())
            .child(
                div()
                    .debug_selector(move || format!("code-tab-cursor-{line}-{column}"))
                    .child(self.path_bar.clone()),
            )
            .children(render_banners(self, palette, cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(bounds_tracker(self.body_bounds.clone()))
                    .child(render_code_body(self, palette, cx))
                    .children(self.render_change_marks(cx))
                    .children(self.render_change_peek(palette, cx))
                    .child(
                        v_flex()
                            .absolute()
                            .top_0()
                            .right(px(28.0))
                            .left(px(12.0))
                            .items_end()
                            .gap_1()
                            .child(self.find.clone())
                            .children(render_original_request(&self.state, self.side, cx)),
                    ),
            )
    }
}
