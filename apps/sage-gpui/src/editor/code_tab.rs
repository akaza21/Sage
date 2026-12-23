//! Syntax-highlighted code editor tab backed by `gpui_component::input::Editor`.
//!
//! Emits local `CodeTabEvent::CursorChanged` to `EditorView` (zero `WorkbenchState::notify()`
//! storm on cursor movement). The text and its saved state live in the `CodeDocument` that both
//! sides share; cursor, scroll place and find box belong to this view.

use std::ops::Range;

use gpui::{
    App, Context, Entity, EventEmitter, Global, KeyBinding, Subscription, Task, Window, actions,
    div, prelude::*,
};
use gpui_component::input::{
    EditorState, GutterDecorationCollection, InputEvent, InputState, RangeDecorationCollection,
    TabSize,
};
use sage_workbench_store::EditorPlace;

use crate::state::{EditorSideAt, WorkbenchState};

use super::code_document::{CodeDocument, DocumentEvent};
use super::code_tab_bar::{
    infer_language, read_editor_prefs, render_code_body, render_conflict_banner,
    render_revert_confirm_banner, sync_editor_settings_and_line,
};
use super::code_tab_find::render_floating_find;
use super::path_bar::PathBar;
use super::rail_search_model::SearchJumpTarget;
use super::tab_strip::open_tab_for_project;

const CODE_EDITOR_KEY_CONTEXT: &str = "CodeEditor";

actions!(
    sage_code_editor,
    [FindInFile, GoToLine, SaveFile, CloseFindBar]
);

pub(super) enum CodeTabEvent {
    CursorChanged(usize, usize),
    Focused,
}

struct CodeEditorKeybindingsRegistered;

impl Global for CodeEditorKeybindingsRegistered {}

fn ensure_code_editor_keybindings(cx: &mut App) {
    if cx.has_global::<CodeEditorKeybindingsRegistered>() {
        return;
    }
    cx.set_global(CodeEditorKeybindingsRegistered);
    let ctx = Some(CODE_EDITOR_KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new(
            crate::shell::platform_chord("cmd-f", "ctrl-f"),
            FindInFile,
            ctx,
        ),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-g", "ctrl-g"),
            GoToLine,
            ctx,
        ),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-s", "ctrl-s"),
            SaveFile,
            ctx,
        ),
        KeyBinding::new("escape", CloseFindBar, ctx),
    ]);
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
    pub(super) side: EditorSideAt,
    pub(super) document: Entity<CodeDocument>,
    path_bar: Entity<PathBar>,
    pub(super) editor: Entity<EditorState>,
    pub(super) gutter_decorations: GutterDecorationCollection,
    pub(super) match_decorations: RangeDecorationCollection,
    pub(super) find_input: Entity<InputState>,
    pub(super) replace_input: Entity<InputState>,
    pub(super) goto_input: Entity<InputState>,
    pub(super) find_open: bool,
    pub(super) goto_open: bool,
    pub(super) find_matches: Vec<Range<usize>>,
    pub(super) active_match_idx: usize,
    pub(super) language: &'static str,
    pub(super) last_cursor: (usize, usize),
    pub(super) applied_settings_rev: u64,
    pub(super) editor_font_size: f32,
    pub(super) shown_load: u64,
    pub(super) pending_jump: Option<SearchJumpTarget>,
    pub(super) pending_place: Option<EditorPlace>,
    pub(super) place_task: Option<Task<()>>,
    pub(super) focus_find_pending: bool,
    pub(super) focus_goto_pending: bool,
    pub(super) focus_editor_pending: bool,
    pub(super) find_debounce_task: Option<Task<()>>,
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
        ensure_code_editor_keybindings(cx);
        let (tab_id, project_id, resource) = {
            let document = document.read(cx);
            (
                document.tab_id.clone(),
                document.project_id.clone(),
                document.resource.clone(),
            )
        };
        let language = infer_language(&resource.relative_path);
        let (ed_settings, settings_rev) = {
            let s = state.read(cx);
            (s.editor_settings.clone(), s.editor_settings_revision)
        };
        let path_bar = cx.new(|_| PathBar::new(state.clone(), project_id, resource));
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
            if !matches!(event, InputEvent::Change) || this.has_old_text(cx) {
                return;
            }
            let (text, view) = (editor.read(cx).value(), cx.weak_entity());
            this.document
                .update(cx, |document, cx| document.edit(text, view, cx));
            if this.find_open {
                this.schedule_recompute_matches(cx);
            } else {
                this.match_decorations.set(Vec::new(), cx);
            }
            cx.notify();
        });
        let document_sub = cx.subscribe_in(
            &document,
            window,
            |this, _, event: &DocumentEvent, window, cx| match event {
                DocumentEvent::Edited => this.follow_document(window, cx),
                DocumentEvent::GutterChanged => this.apply_gutter_decorations(cx),
            },
        );
        let changed_sub = cx.observe(&document, |_, _, cx| cx.notify());
        let focus = editor.read(cx).focus_handle(cx);
        let focus_sub = cx.on_focus_in(&focus, window, |_, _, cx| cx.emit(CodeTabEvent::Focused));
        let cursor_sub = cx.observe(&editor, |this, editor, cx| {
            this.sync_cursor_position(&editor, cx);
            this.record_place_soon(cx);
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
                || this.document.read(cx).last_git_rev != s.git_revision
            {
                cx.notify();
            }
        });

        let pending_place = state.read(cx).editor_place(side, &tab_id);
        Self {
            state,
            side,
            document,
            path_bar,
            editor,
            gutter_decorations,
            match_decorations,
            find_input,
            replace_input,
            goto_input,
            find_open: false,
            goto_open: false,
            find_matches: Vec::new(),
            active_match_idx: 0,
            language,
            last_cursor: (1, 1),
            applied_settings_rev: settings_rev,
            editor_font_size: font_size,
            shown_load: 0,
            pending_jump: None,
            pending_place,
            place_task: None,
            focus_find_pending: false,
            focus_goto_pending: false,
            focus_editor_pending: false,
            find_debounce_task: None,
            _subs: vec![
                editor_sub,
                document_sub,
                changed_sub,
                focus_sub,
                cursor_sub,
                find_sub,
                replace_sub,
                goto_sub,
                state_sub,
            ],
        }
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

    /// The keyboard goes to the text as soon as it is there.
    pub(super) fn focus_editor(&mut self, cx: &mut Context<Self>) {
        self.focus_editor_pending = true;
        cx.notify();
    }

    pub(super) fn open_diff(&mut self, cx: &mut Context<Self>) {
        let document = self.document.read(cx);
        let (project_id, resource) = (document.project_id.clone(), document.resource.clone());
        open_tab_for_project(&self.state, project_id, resource, true, cx);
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
        self.document
            .update(cx, |document, cx| document.save_now(cx));
    }

    fn on_close_find_bar(&mut self, _: &CloseFindBar, window: &mut Window, cx: &mut Context<Self>) {
        let asks_to_revert = self.document.read(cx).confirm_revert;
        if self.find_open || self.goto_open || asks_to_revert {
            self.document
                .update(cx, |document, cx| document.ask_to_revert(false, cx));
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
        self.document
            .update(cx, |document, cx| document.sync_from_disk_on_git_change(cx));
        self.show_loaded_text(window, cx);
        let ready = {
            let document = self.document.read(cx);
            !document.loading && document.load_error.is_none()
        };
        if ready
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

        if ready && std::mem::take(&mut self.focus_editor_pending) {
            self.editor.update(cx, |ed, cx| ed.focus(window, cx));
        }

        let palette = self.state.read(cx).palette();
        let document = self.document.read(cx);
        let (can_overwrite, saving) = (document.conflict_disk.is_some(), document.saving);
        let has_changes = document
            .last_diff
            .as_ref()
            .is_some_and(|diff| !diff.hunks.is_empty());
        let asks_to_revert = document.confirm_revert;
        let conflict = document
            .conflict_message
            .clone()
            .map(|msg| render_conflict_banner(msg, can_overwrite, saving, palette, cx));
        let revert_confirm = asks_to_revert.then(|| render_revert_confirm_banner(palette, cx));
        let overlay =
            (self.find_open || self.goto_open).then(|| render_floating_find(self, palette, cx));
        let body = render_code_body(self, palette, cx);
        let (line, column) = self.last_cursor;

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
            .capture_action(cx.listener(Self::undo_in_last_edited_view))
            .capture_action(cx.listener(Self::redo_in_last_edited_view))
            .debug_selector(move || {
                let changes = if has_changes { "dirty" } else { "clean" };
                format!("code-tab-gutter-{changes}")
            })
            .child(
                div()
                    .debug_selector(move || format!("code-tab-cursor-{line}-{column}"))
                    .child(self.path_bar.clone()),
            )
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
                    .child(body)
                    .when_some(overlay, |this, panel| {
                        this.child(div().absolute().top_2().right_3().child(panel))
                    }),
            )
    }
}
