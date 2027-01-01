use std::ops::Range;

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use gpui::{
    App, Bounds, ClipboardItem, Context, Entity, EntityInputHandler, Focusable as _, KeyDownEvent,
    Keystroke, Pixels, Point, UTF16Selection, Window, px, size,
};
use gpui_component::input::InputState;

use super::is_terminal_visible_in_ui;
use super::selection::needs_multiline_paste_guard;
use super::vt_keys::{
    encode_keystroke_with_mode, is_copy_shortcut, is_find_shortcut, is_only_shift,
    is_paste_shortcut, line_breaks_as_enter, wrap_bracketed_paste,
};
use super::{BottomPanelTab, OutputCommand, TerminalCommand, TerminalDock, ViewportGeometry};
use crate::shell_shared::keybindings::ToggleTerminal;

impl TerminalDock {
    pub(super) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.paste_text_with_guard(text, cx);
        }
    }

    fn uses_mode(&self, mode: TermMode) -> bool {
        self.active_tab()
            .is_some_and(|tab| tab.term.mode().contains(mode))
    }

    fn paste_text_with_guard(&mut self, text: String, cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        if self.active_tab().is_none() {
            let is_one_line = !needs_multiline_paste_guard(&text, false);
            self.keep_typed(is_one_line.then(|| wrap_bracketed_paste(&text, false)));
        } else if needs_multiline_paste_guard(&text, self.uses_mode(TermMode::BRACKETED_PASTE)) {
            self.pending_paste = Some(text);
            cx.notify();
        } else {
            self.paste_text(&text, cx);
        }
    }

    pub fn run_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.active_panel_tab = BottomPanelTab::Terminal;
        self.output_feed = None;
        self.state
            .update(cx, |state, cx| state.open_terminal_surface(cx));
        self.sync_problems_active(cx);
        if self.active_tab().is_some_and(|tab| !tab.ended) {
            self.paste_text(text, cx);
            self.write_to_program(b"\r".to_vec(), cx);
        } else {
            self.spawn_session(Some(text.to_owned()), false, cx);
        }
    }

    pub(super) fn confirm_pending_paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.pending_paste.take() {
            self.paste_text(&text, cx);
            cx.notify();
        }
    }

    fn paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let bracketed = self.uses_mode(TermMode::BRACKETED_PASTE);
        self.send_input(wrap_bracketed_paste(text, bracketed), cx);
    }

    fn type_into_program(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            tab.term.selection = None;
        } else {
            return self.keep_typed(Some(bytes));
        }
        self.send_input(bytes, cx);
    }

    fn keep_typed(&mut self, bytes: Option<Vec<u8>>) {
        if let Some(tab_id) = self.active_tab_id() {
            self.registry.keep_typed(tab_id, bytes);
        }
    }

    pub(super) fn takes_text(&self) -> bool {
        self.active_tab().is_some_and(|tab| !tab.ended) || self.active_shell_is_starting()
    }

    pub(super) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let types_in =
            |input: &Entity<InputState>| input.read(cx).focus_handle(cx).is_focused(window);
        let finds = self.find_open && types_in(&self.find_input);
        if finds || (self.renaming_tab.is_some() && types_in(&self.rename_input)) {
            if event.keystroke.key.eq_ignore_ascii_case("escape") {
                if finds {
                    self.close_find(window, cx);
                } else {
                    self.cancel_rename_tab(window, cx);
                }
                cx.stop_propagation();
            }
            return;
        }
        let mods = event.keystroke.modifiers;
        let is_text = event.prefer_character_input || event.keystroke.key.is_empty();
        if is_text && !mods.control && !mods.alt && !mods.platform {
            return;
        }
        if self.handle_keystroke(&event.keystroke, cx) {
            cx.stop_propagation();
        }
    }

    pub(super) fn handle_keystroke(
        &mut self,
        keystroke: &Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        if !is_terminal_visible_in_ui(self.state.read(cx))
            || !self.terminal_on_top(cx)
            || runs_panel_command(keystroke, cx)
        {
            return false;
        }
        if keystroke.key.eq_ignore_ascii_case("escape")
            && (self.header_menu.take().is_some()
                || self.pending_paste.take().is_some()
                || std::mem::take(&mut self.find_open))
        {
            self.forget_matches();
            cx.notify();
            return true;
        }
        if is_find_shortcut(keystroke) {
            self.open_find(cx);
            return true;
        }
        if is_copy_shortcut(keystroke) {
            self.copy_selection(cx);
            return true;
        }
        if is_paste_shortcut(keystroke) {
            self.paste_clipboard(cx);
            return true;
        }
        let page = match keystroke.key.as_str() {
            _ if !is_only_shift(keystroke.modifiers) => None,
            "pageup" => Some(Scroll::PageUp),
            "pagedown" => Some(Scroll::PageDown),
            _ => None,
        };
        if let Some(page) = page.filter(|_| !self.uses_mode(TermMode::ALT_SCREEN))
            && let Some(tab) = self.input_tab_mut()
        {
            tab.term.scroll_display(page);
            cx.notify();
            return true;
        }
        let app_cursor = self.uses_mode(TermMode::APP_CURSOR);
        let bytes = encode_keystroke_with_mode(keystroke, app_cursor);
        let Some(bytes) = bytes.filter(|_| self.takes_text()) else {
            return false;
        };
        self.type_into_program(bytes, cx);
        true
    }
}

impl EntityInputHandler for TerminalDock {
    fn text_for_range(
        &mut self,
        _range: Range<usize>,
        _adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        self.takes_text().then_some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.ime_marked_text
            .as_deref()
            .map(|text| 0..text.encode_utf16().count())
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.ime_marked_text.take().is_some() {
            cx.notify();
        }
    }

    fn paste(&mut self, item: ClipboardItem, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.paste_text_with_guard(text, cx);
        }
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_marked_text = None;
        if !text.is_empty() && is_terminal_visible_in_ui(self.state.read(cx)) {
            self.type_into_program(line_breaks_as_enter(text).into_bytes(), cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ime_marked_text = (!new_text.is_empty()).then(|| new_text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let ViewportGeometry { cell, .. } = self.viewport_geom.get();
        let at = cell.cursor_place(&self.active_tab()?.term);
        let area = size(px(cell.width), px(cell.height));
        Some(Bounds::new(element_bounds.origin + at, area))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }

    fn accepts_text_input(&self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        is_terminal_visible_in_ui(self.state.read(cx)) && self.takes_text()
    }
}

pub(super) fn runs_panel_command(keystroke: &Keystroke, cx: &App) -> bool {
    let keymap = cx.key_bindings();
    let keymap = keymap.borrow();
    keymap.bindings().any(|binding| {
        let command = binding.action().as_any();
        (command.is::<ToggleTerminal>()
            || command.is::<OutputCommand>()
            || command.is::<TerminalCommand>())
            && binding.match_keystrokes(std::slice::from_ref(keystroke)) == Some(false)
    })
}
