//! Syntax-highlighted code editor tab backed by `gpui_component::input::Editor`.
//!
//! Emits local `CodeTabEvent::CursorChanged` to `EditorView` (zero `WorkbenchState::notify()`
//! storm on cursor movement), preserves in-flight dirty edits across async saves, and supports
//! save-conflict Overwrite (`Keep mine`) via `sage_editor::rebase_buffer`.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    Bounds, Context, Entity, EventEmitter, FocusHandle, Pixels, Subscription, Task, Window, div,
    prelude::*,
};
use gpui_component::input::{
    EditorState, GutterDecorationCollection, InputEvent, InputState, RangeDecorationCollection,
    Rope, TabSize,
};
use sage_domain::editor::{DocumentVersion, FileDiff};
use sage_domain::resource::ResourceRef;

use crate::popover::bounds_tracker;
use crate::state::WorkbenchState;

use super::change_marks::MarkedChange;
use super::change_peek::ChangePeek;
use super::code_tab_bar::{
    infer_language, read_editor_prefs, render_code_body, render_conflict_banner,
    render_revert_confirm_banner, render_toolbar, sync_editor_settings_and_line,
};
use super::code_tab_find::render_floating_find;
use super::code_tab_keys::{
    CODE_EDITOR_KEY_CONTEXT, CloseFindBar, FindInFile, GoToLine, SaveFile,
    ensure_code_editor_keybindings,
};
use super::diff_tab::{NextChange, PreviousChange};
use super::rail_search_model::SearchJumpTarget;
use super::tab_strip::open_tab_for_project;

pub(super) enum CodeTabEvent {
    CursorChanged(usize, usize),
}

pub fn format_line_ending_label(raw: &str) -> &'static str {
    if raw.eq_ignore_ascii_case("crlf") {
        "CRLF"
    } else {
        "LF"
    }
}

pub(super) struct CodeTabView {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) tab_id: String,
    pub(super) project_id: String,
    pub(super) resource: ResourceRef,
    pub(super) editor: Entity<EditorState>,
    pub(super) gutter_decorations: GutterDecorationCollection,
    pub(super) match_decorations: RangeDecorationCollection,
    pub(super) find_input: Entity<InputState>,
    pub(super) replace_input: Entity<InputState>,
    pub(super) goto_input: Entity<InputState>,
    pub(super) find_open: bool,
    pub(super) goto_open: bool,
    pub(super) find_matches: Vec<Range<usize>>,
    pub(super) matched_text: Rope,
    pub(super) active_match_idx: usize,
    pub(super) saved_content: String,
    pub(super) doc_base: Option<DocumentVersion>,
    pub(super) conflict_disk: Option<DocumentVersion>,
    pub(super) doc_line_ending: String,
    pub(super) doc_revision: u64,
    pub(super) edit_seq: u64,
    pub(super) conflict_message: Option<String>,
    pub(super) confirm_revert: bool,
    pub(super) language: &'static str,
    pub(super) dirty: bool,
    pub(super) saving: bool,
    pub(super) loading: bool,
    pub(super) load_error: Option<String>,
    pub(super) last_cursor: (usize, usize),
    pub(super) last_diff: Option<FileDiff>,
    pub(super) changes: Vec<MarkedChange>,
    pub(super) peek: Option<ChangePeek>,
    pub(super) peek_focus: FocusHandle,
    pub(super) peek_task: Option<Task<()>>,
    pub(super) change_action: Option<Task<()>>,
    pub(super) body_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) applied_settings_rev: u64,
    pub(super) last_git_rev: u64,
    pub(super) last_save_rev: u64,
    pub(super) last_doc_rev: u64,
    pub(super) disk_stale: bool,
    pub(super) editor_font_size: f32,
    pub(super) pending_editor_content: Option<String>,
    pub(super) pending_jump: Option<SearchJumpTarget>,
    pub(super) focus_find_pending: bool,
    pub(super) focus_goto_pending: bool,
    pub(super) load_task: Option<Task<()>>,
    pub(super) save_task: Option<Task<()>>,
    pub(super) gutter_task: Option<Task<()>>,
    pub(super) disk_sync_task: Option<Task<()>>,
    pub(super) find_debounce_task: Option<Task<()>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<CodeTabEvent> for CodeTabView {}

impl CodeTabView {
    pub(super) fn new(
        state: Entity<WorkbenchState>,
        tab_id: String,
        project_id: String,
        resource: ResourceRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        ensure_code_editor_keybindings(cx);
        let language = infer_language(&resource.relative_path);
        let (ed_settings, settings_rev, initial_git_rev, initial_save_rev) = {
            let s = state.read(cx);
            (
                s.editor_settings.clone(),
                s.editor_settings_revision,
                s.git_revision,
                s.editor_save_revision,
            )
        };
        let (font_size, tab_size, insert_spaces, word_wrap, line_numbers, indent_guides) =
            read_editor_prefs(&ed_settings);
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(language)
                .line_number(line_numbers)
                .soft_wrap(word_wrap)
                .indent_guides(indent_guides)
                .tab_size(TabSize {
                    tab_size,
                    hard_tabs: !insert_spaces,
                })
                .searchable(false)
        });
        let gutter_decorations = editor.update(cx, |ed, cx| {
            ed.create_gutter_decorations_collection(Vec::new(), cx)
        });
        let match_decorations = editor.update(cx, |ed, cx| {
            ed.create_range_decorations_collection(Vec::new(), cx)
        });
        let find_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find…"));
        let replace_input = cx.new(|cx| InputState::new(window, cx).placeholder("Replace…"));
        let goto_input = cx.new(|cx| InputState::new(window, cx).placeholder("Line number…"));

        let editor_sub = cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) && !this.loading {
                this.confirm_revert = false;
                let current = editor.read(cx).value();
                let next_dirty = this.conflict_message.is_some()
                    || current.as_ref() != this.saved_content.as_str();
                if next_dirty || this.dirty {
                    this.edit_seq = this.edit_seq.wrapping_add(1);
                    this.disk_sync_task = None;
                }
                if this.dirty != next_dirty {
                    this.dirty = next_dirty;
                    this.sync_tab_dirty(next_dirty, cx);
                }
                if this.find_open {
                    this.schedule_recompute_matches(cx);
                } else {
                    this.match_decorations.set(Vec::new(), cx);
                }
                cx.notify();
            }
        });
        let cursor_sub = cx.observe(&editor, |this, editor, cx| {
            this.sync_cursor_position(&editor, cx);
        });
        let find_sub =
            cx.subscribe_in(
                &find_input,
                window,
                |this, _, ev: &InputEvent, win, cx| match ev {
                    InputEvent::Change => {
                        this.recompute_matches(cx);
                        cx.notify();
                    }
                    InputEvent::PressEnter { shift, .. } => {
                        this.step_match(!shift, win, cx);
                    }
                    _ => {}
                },
            );
        let replace_sub = cx.subscribe_in(
            &replace_input,
            window,
            |this, _, ev: &InputEvent, win, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.replace_current(win, cx);
                }
            },
        );
        let goto_sub = cx.subscribe_in(&goto_input, window, |this, _, ev: &InputEvent, win, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.submit_goto_line(win, cx);
            }
        });
        let state_sub = cx.observe(&state, |this, state, cx| {
            let s = state.read(cx);
            if this.applied_settings_rev != s.editor_settings_revision
                || this.last_git_rev != s.git_revision
            {
                cx.notify();
            }
        });

        let mut view = Self {
            state,
            tab_id,
            project_id,
            resource,
            editor,
            gutter_decorations,
            match_decorations,
            find_input,
            replace_input,
            goto_input,
            find_open: false,
            goto_open: false,
            find_matches: Vec::new(),
            matched_text: Rope::new(),
            active_match_idx: 0,
            saved_content: String::new(),
            doc_base: None,
            conflict_disk: None,
            doc_line_ending: "none".into(),
            doc_revision: 0,
            edit_seq: 0,
            conflict_message: None,
            confirm_revert: false,
            language,
            dirty: false,
            saving: false,
            loading: true,
            load_error: None,
            last_cursor: (1, 1),
            last_diff: None,
            changes: Vec::new(),
            peek: None,
            peek_focus: cx.focus_handle(),
            peek_task: None,
            change_action: None,
            body_bounds: Rc::default(),
            applied_settings_rev: settings_rev,
            last_git_rev: initial_git_rev,
            last_save_rev: initial_save_rev,
            last_doc_rev: 0,
            disk_stale: false,
            editor_font_size: font_size,
            pending_editor_content: None,
            pending_jump: None,
            focus_find_pending: false,
            focus_goto_pending: false,
            load_task: None,
            save_task: None,
            gutter_task: None,
            disk_sync_task: None,
            find_debounce_task: None,
            _subs: vec![
                editor_sub,
                cursor_sub,
                find_sub,
                replace_sub,
                goto_sub,
                state_sub,
            ],
        };
        view.spawn_load_document(cx);
        view.refresh_git_gutter(cx);
        view
    }

    pub(super) fn language(&self) -> &'static str {
        self.language
    }

    pub(super) fn line_ending_label(&self) -> &'static str {
        format_line_ending_label(&self.doc_line_ending)
    }

    pub(super) fn cursor_line_col(&self) -> (usize, usize) {
        self.last_cursor
    }

    pub(super) fn save_and_close(&mut self, cx: &mut Context<Self>) {
        self.disk_sync_task = None;
        self.save(true, cx);
    }

    pub(super) fn discard_and_close(&mut self, cx: &mut Context<Self>) {
        self.reload_from_disk(true, cx);
    }

    pub(super) fn open_diff(&mut self, cx: &mut Context<Self>) {
        open_tab_for_project(
            &self.state,
            self.project_id.clone(),
            self.resource.clone(),
            true,
            cx,
        );
    }

    pub(super) fn request_revert(&mut self, cx: &mut Context<Self>) {
        self.confirm_revert = true;
        cx.notify();
    }

    pub(super) fn cancel_revert(&mut self, cx: &mut Context<Self>) {
        self.confirm_revert = false;
        cx.notify();
    }

    fn on_find_in_file(&mut self, _: &FindInFile, _: &mut Window, cx: &mut Context<Self>) {
        self.find_open = true;
        self.focus_find_pending = true;
        self.recompute_matches(cx);
        cx.notify();
    }

    fn on_go_to_line(&mut self, _: &GoToLine, _: &mut Window, cx: &mut Context<Self>) {
        self.goto_open = true;
        self.focus_goto_pending = true;
        cx.notify();
    }

    fn on_save_file(&mut self, _: &SaveFile, _: &mut Window, cx: &mut Context<Self>) {
        self.disk_sync_task = None;
        self.save(false, cx);
    }

    fn on_close_find_bar(&mut self, _: &CloseFindBar, window: &mut Window, cx: &mut Context<Self>) {
        if self.cancel_undo(window, cx) || self.close_peek(window, cx) {
            return;
        }
        if self.find_open || self.goto_open || self.confirm_revert {
            self.confirm_revert = false;
            self.close_overlays(cx);
            self.editor.update(cx, |ed, cx| ed.focus(window, cx));
        } else {
            cx.propagate();
        }
    }
}

impl Render for CodeTabView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        sync_editor_settings_and_line(self, window, cx);
        self.sync_from_disk_on_git_change(cx);
        if let Some(content) = self.pending_editor_content.take() {
            self.replace_text_in_place(content, window, cx);
            self.apply_gutter_decorations(cx);
            if self.find_open {
                self.recompute_matches(cx);
            }
        }
        if !self.loading
            && self.load_error.is_none()
            && let Some(target) = self.pending_jump.take()
        {
            self.apply_jump_to_match(target, window, cx);
        }
        if self.focus_find_pending {
            self.focus_find_pending = false;
            self.find_input.update(cx, |inp, cx| inp.focus(window, cx));
        }
        if self.focus_goto_pending {
            self.focus_goto_pending = false;
            self.goto_input.update(cx, |inp, cx| inp.focus(window, cx));
        }

        let palette = self.state.read(cx).palette();
        let toolbar = render_toolbar(self, palette, cx);
        let conflict = self.conflict_message.clone().map(|msg| {
            render_conflict_banner(msg, self.conflict_disk.is_some(), self.saving, palette, cx)
        });
        let revert_confirm = self
            .confirm_revert
            .then(|| render_revert_confirm_banner(palette, cx));
        let overlay =
            (self.find_open || self.goto_open).then(|| render_floating_find(self, palette, cx));
        let body = render_code_body(self, palette);
        let marks = self.render_change_marks(cx);
        let peek = self.render_change_peek(palette, cx);

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .key_context(CODE_EDITOR_KEY_CONTEXT)
            .on_action(cx.listener(Self::on_find_in_file))
            .on_action(cx.listener(Self::on_go_to_line))
            .on_action(cx.listener(Self::on_save_file))
            .on_action(cx.listener(Self::on_close_find_bar))
            .on_action(cx.listener(|this, _: &NextChange, window, cx| {
                this.step_change(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &PreviousChange, window, cx| {
                this.step_change(false, window, cx);
            }))
            .child(toolbar)
            .when_some(conflict, |this, banner| this.child(banner))
            .when_some(revert_confirm, |this, banner| this.child(banner))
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
                    .when_some(overlay, |this, panel| {
                        this.child(div().absolute().top_2().right_3().child(panel))
                    }),
            )
    }
}
