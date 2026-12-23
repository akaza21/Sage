//! Syntax-highlighted code editor tab backed by `gpui_component::input::Editor`.
//!
//! Emits local `CodeTabEvent::CursorChanged` to `EditorView` (zero `WorkbenchState::notify()`
//! storm on cursor movement). The text and its saved state live in the `CodeDocument` that both
//! sides share; cursor, scroll place and find box belong to this view.

use gpui::{
    App, Context, Entity, EventEmitter, Focusable as _, Global, KeyBinding, Subscription, Window,
    actions, div, prelude::*, px,
};
use gpui_component::input::{
    EditorState, GutterDecorationCollection, InputEvent, RangeDecorationCollection, TabSize,
};
use gpui_component::v_flex;

use sage_domain::resource::ResourceRef;

use crate::state::{ActiveOverlay, EditorSideAt, WorkbenchState};

use super::code_document::{CodeDocument, DocumentEvent};
use super::code_tab_bar::{
    infer_language, read_editor_prefs, render_code_body, render_conflict_banner,
    render_revert_confirm_banner, sync_editor_settings_and_line,
};
use super::code_tab_find::FindWidget;
use super::code_tab_place::PlaceMemory;
use super::path_bar::PathBar;
use super::rail_search_model::SearchJumpTarget;

const CODE_EDITOR_KEY_CONTEXT: &str = "CodeEditor";

actions!(
    sage_code_editor,
    [
        FindInFile,
        ReplaceInFile,
        FindNext,
        FindPrevious,
        ReplaceAllInFile,
        GoToLine,
        GoToSymbol,
        SaveFile,
        CloseFindBar
    ]
);

pub(super) enum CodeTabEvent {
    CursorChanged,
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
    let find = crate::shell::platform_chord("cmd-f", "ctrl-f");
    cx.bind_keys([
        KeyBinding::new(find, FindInFile, ctx),
        KeyBinding::new(find, FindInFile, Some("CodeEditor > Input")),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-alt-f", "ctrl-h"),
            ReplaceInFile,
            ctx,
        ),
        KeyBinding::new("f3", FindNext, ctx),
        KeyBinding::new("shift-f3", FindPrevious, ctx),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-alt-enter", "ctrl-alt-enter"),
            ReplaceAllInFile,
            ctx,
        ),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-g", "ctrl-g"),
            GoToLine,
            ctx,
        ),
        KeyBinding::new(
            crate::shell::platform_chord("cmd-shift-o", "ctrl-shift-o"),
            GoToSymbol,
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
    pub(super) find: Entity<FindWidget>,
    pub(super) language: &'static str,
    pub(super) last_cursor: (usize, usize),
    pub(super) applied_settings_rev: u64,
    pub(super) editor_font_size: f32,
    pub(super) shown_load: u64,
    pub(super) pending_jump: Option<SearchJumpTarget>,
    pub(super) place: PlaceMemory,
    pub(super) focus_editor_pending: bool,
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
        let find = cx.new(|cx| FindWidget::new(state.clone(), editor.clone(), window, cx));

        let editor_sub = cx.subscribe(&editor, |this, editor, event: &InputEvent, cx| {
            if !matches!(event, InputEvent::Change) || this.has_old_text(cx) {
                return;
            }
            let (text, view) = (editor.read(cx).value(), cx.weak_entity());
            this.document
                .update(cx, |document, cx| document.edit(text, view, cx));
            this.match_decorations.set(Vec::new(), cx);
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
        let cursor_sub = cx.observe(&editor, Self::sync_cursor_position);
        let state_sub = cx.observe(&state, |this, state, cx| {
            let s = state.read(cx);
            if this.applied_settings_rev != s.editor_settings_revision
                || this.document.read(cx).last_git_rev != s.git_revision
            {
                cx.notify();
            }
        });

        let place = PlaceMemory::of_tab(side, &tab_id, state.read(cx));
        Self {
            state,
            side,
            document,
            path_bar,
            editor,
            gutter_decorations,
            match_decorations,
            find,
            language,
            last_cursor: (1, 1),
            applied_settings_rev: settings_rev,
            editor_font_size: font_size,
            shown_load: 0,
            pending_jump: None,
            place,
            focus_editor_pending: false,
            _subs: vec![
                editor_sub,
                document_sub,
                changed_sub,
                focus_sub,
                cursor_sub,
                state_sub,
            ],
        }
    }

    pub(super) fn follow_moved_file(
        &mut self,
        project_id: &str,
        to: &ResourceRef,
        cx: &mut Context<Self>,
    ) {
        self.language = infer_language(&to.relative_path);
        self.editor
            .update(cx, |editor, cx| editor.set_highlighter(self.language, cx));
        let state = self.state.clone();
        self.path_bar = cx.new(|_| PathBar::new(state, project_id.to_owned(), to.clone()));
        cx.notify();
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

    fn on_go_to_line(&mut self, _: &GoToLine, _: &mut Window, cx: &mut Context<Self>) {
        self.open_in_notch(ActiveOverlay::GoToLine, cx);
    }

    fn on_go_to_symbol(&mut self, _: &GoToSymbol, _: &mut Window, cx: &mut Context<Self>) {
        self.open_in_notch(ActiveOverlay::GoToSymbol, cx);
    }

    pub(super) fn open_in_notch(&self, search: ActiveOverlay, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.overlay = Some(search);
            cx.notify();
        });
    }

    fn on_save_file(&mut self, _: &SaveFile, _: &mut Window, cx: &mut Context<Self>) {
        self.document
            .update(cx, |document, cx| document.save_now(cx));
    }

    fn on_close_find_bar(&mut self, _: &CloseFindBar, window: &mut Window, cx: &mut Context<Self>) {
        let asks_to_revert = self.document.read(cx).confirm_revert;
        if self.find.read(cx).is_open() || asks_to_revert {
            self.document
                .update(cx, |document, cx| document.ask_to_revert(false, cx));
            self.find.update(cx, |find, cx| find.close(window, cx));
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
        if ready && let Some(target) = self.pending_jump.take() {
            self.apply_jump_to_match(target, window, cx);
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
            .on_action(cx.listener(Self::on_replace_in_file))
            .on_action(cx.listener(Self::on_find_next))
            .on_action(cx.listener(Self::on_find_previous))
            .when(self.find.read(cx).can_replace_all(cx), |tab| {
                tab.on_action(cx.listener(Self::on_replace_all))
            })
            .on_action(cx.listener(Self::on_go_to_line))
            .on_action(cx.listener(Self::on_go_to_symbol))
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
                    .child(
                        v_flex()
                            .absolute()
                            .top_0()
                            .right(px(28.0))
                            .left(px(12.0))
                            .items_end()
                            .gap_1()
                            .child(self.find.clone()),
                    ),
            )
    }
}
