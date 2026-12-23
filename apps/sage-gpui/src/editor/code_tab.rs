//! Syntax-highlighted code editor tab backed by `gpui_component::input::Editor`.
//!
//! Emits local `CodeTabEvent::CursorChanged` to `EditorView` (zero `WorkbenchState::notify()`
//! storm on cursor movement), preserves in-flight dirty edits across async saves, and supports
//! save-conflict Overwrite (`Keep mine`) via `sage_editor::rebase_buffer`.

use gpui::{
    App, Context, Entity, EventEmitter, Global, KeyBinding, Subscription, Task, Window, actions,
    div, prelude::*, px,
};
use gpui_component::input::{
    EditorState, GutterDecorationCollection, InputEvent, RangeDecorationCollection, TabSize,
};
use gpui_component::v_flex;
use sage_domain::editor::{DocumentVersion, FileDiff};
use sage_domain::resource::ResourceRef;

use crate::state::{ActiveOverlay, WorkbenchState};

use super::code_tab_bar::{
    infer_language, read_editor_prefs, render_code_body, render_conflict_banner,
    render_revert_confirm_banner, render_toolbar, sync_editor_settings_and_line,
};
use super::code_tab_find::FindWidget;
use super::rail_search_model::SearchJumpTarget;
use super::tab_strip::open_tab_for_project;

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
    CursorChanged(usize, usize),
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
    pub(super) tab_id: String,
    pub(super) project_id: String,
    pub(super) resource: ResourceRef,
    pub(super) editor: Entity<EditorState>,
    pub(super) gutter_decorations: GutterDecorationCollection,
    pub(super) match_decorations: RangeDecorationCollection,
    pub(super) find: Entity<FindWidget>,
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
    pub(super) applied_settings_rev: u64,
    pub(super) last_git_rev: u64,
    pub(super) last_save_rev: u64,
    pub(super) last_doc_rev: u64,
    pub(super) disk_stale: bool,
    pub(super) editor_font_size: f32,
    pub(super) pending_editor_content: Option<String>,
    pub(super) pending_jump: Option<SearchJumpTarget>,
    pub(super) load_task: Option<Task<()>>,
    pub(super) save_task: Option<Task<()>>,
    pub(super) gutter_task: Option<Task<()>>,
    pub(super) disk_sync_task: Option<Task<()>>,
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
        let find = cx.new(|cx| FindWidget::new(state.clone(), editor.clone(), window, cx));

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
                this.match_decorations.set(Vec::new(), cx);
                cx.notify();
            }
        });
        let cursor_sub = cx.observe(&editor, |this, editor, cx| {
            this.sync_cursor_position(&editor, cx);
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
            find,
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
            applied_settings_rev: settings_rev,
            last_git_rev: initial_git_rev,
            last_save_rev: initial_save_rev,
            last_doc_rev: 0,
            disk_stale: false,
            editor_font_size: font_size,
            pending_editor_content: None,
            pending_jump: None,
            load_task: None,
            save_task: None,
            gutter_task: None,
            disk_sync_task: None,
            _subs: vec![editor_sub, cursor_sub, state_sub],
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
        self.disk_sync_task = None;
        self.save(false, cx);
    }

    fn on_close_find_bar(&mut self, _: &CloseFindBar, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.read(cx).is_open() || self.confirm_revert {
            self.confirm_revert = false;
            self.find.update(cx, |find, cx| find.close(window, cx));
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
            self.editor
                .update(cx, |ed, cx| ed.set_value(content, window, cx));
            self.apply_gutter_decorations(cx);
            self.find.update(cx, |find, cx| find.text_changed(cx));
        }
        if !self.loading
            && self.load_error.is_none()
            && let Some(target) = self.pending_jump.take()
        {
            self.apply_jump_to_match(target, window, cx);
        }

        let palette = self.state.read(cx).palette();
        let toolbar = render_toolbar(self, palette, cx);
        let conflict = self.conflict_message.clone().map(|msg| {
            render_conflict_banner(msg, self.conflict_disk.is_some(), self.saving, palette, cx)
        });
        let revert_confirm = self
            .confirm_revert
            .then(|| render_revert_confirm_banner(palette, cx));
        let body = render_code_body(self, palette);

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
