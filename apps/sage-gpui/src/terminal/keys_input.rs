//! Terminal keyboard, paste, and multi-line paste guard handlers (`T5`, `A3`, `A8`).

use std::ops::Range;

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use gpui::{
    App, Bounds, ClipboardItem, Context, EntityInputHandler, Focusable as _, Keystroke, Pixels,
    Point, Size, UTF16Selection, Window, px,
};

use super::is_terminal_visible_in_ui;
use super::render::{VIEWPORT_PAD_X, VIEWPORT_PAD_Y};
use super::selection::needs_multiline_paste_guard;
use super::vt_keys::{
    encode_keystroke_with_mode, is_copy_shortcut, is_find_shortcut, is_paste_shortcut,
    wrap_bracketed_paste,
};
use super::{OutputCommand, TerminalCommand, TerminalDock};
use crate::shell::ToggleTerminal;

impl TerminalDock {
    pub(super) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|t| !t.is_empty())
        else {
            return;
        };
        self.paste_text_with_guard(&text, cx);
    }

    fn paste_text_with_guard(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            let is_one_line = !needs_multiline_paste_guard(text, false);
            self.keep_typed(is_one_line.then(|| wrap_bracketed_paste(text, false)));
            return;
        };
        let bracketed = tab.term.mode().contains(TermMode::BRACKETED_PASTE);
        if needs_multiline_paste_guard(text, bracketed) {
            self.pending_paste = Some(text.to_owned());
            cx.notify();
            return;
        }
        self.write_paste_text(text, cx);
    }

    pub(crate) fn run_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.state
            .update(cx, |state, cx| state.open_terminal_surface(cx));
        self.output_feed = None;
        if self.active_tab().is_some_and(|tab| !tab.ended) {
            self.write_paste_text(text, cx);
            self.write_active_bytes(b"\r".to_vec(), cx);
        } else {
            self.spawn_session(Some(text.to_owned()), false, cx);
        }
    }

    fn write_committed_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() || !is_terminal_visible_in_ui(self.state.read(cx)) {
            return;
        }
        let bytes = if text.contains('\n') {
            text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
        } else {
            text.as_bytes().to_vec()
        };
        let wrote = {
            let Some(tab) = self.input_tab_mut() else {
                self.keep_typed(Some(bytes));
                return;
            };
            tab.term.selection = None;
            if tab.term.grid().display_offset() > 0 {
                tab.term.scroll_display(Scroll::Bottom);
                cx.notify();
            }
            tab.pty.write_bytes(bytes)
        };
        if !wrote {
            self.notify_input_buffer_full(cx);
        }
    }

    pub(super) fn confirm_pending_paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.pending_paste.take() {
            self.write_paste_text(&text, cx);
            cx.notify();
        }
    }

    fn write_paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let wrote = {
            let Some(tab) = self.input_tab_mut() else {
                return;
            };
            let bracketed = tab.term.mode().contains(TermMode::BRACKETED_PASTE);
            let payload = wrap_bracketed_paste(text, bracketed);
            if tab.term.grid().display_offset() > 0 {
                tab.term.scroll_display(Scroll::Bottom);
                cx.notify();
            }
            tab.pty.write_bytes(payload)
        };
        if !wrote {
            self.notify_input_buffer_full(cx);
        }
    }

    fn keep_typed(&mut self, bytes: Option<Vec<u8>>) -> bool {
        let starting = self
            .active_tab_id()
            .filter(|_| self.active_shell_is_starting());
        if let Some(id) = starting {
            self.registry.keep_typed(id, bytes);
        }
        starting.is_some()
    }

    pub(super) fn takes_text(&self) -> bool {
        self.active_tab().is_some() || self.active_shell_is_starting()
    }

    pub(super) fn write_active_bytes(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let wrote = match self.input_tab_mut() {
            Some(tab) => tab.pty.write_bytes(bytes),
            None => return,
        };
        if !wrote {
            self.notify_input_buffer_full(cx);
        }
    }

    pub(super) fn on_key_down(
        &mut self,
        event: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let find_focused =
            self.find_open && self.find_input.read(cx).focus_handle(cx).is_focused(window);
        let rename_focused = self.renaming_tab.is_some()
            && self
                .rename_input
                .read(cx)
                .focus_handle(cx)
                .is_focused(window);
        if find_focused || rename_focused {
            if event.keystroke.key.eq_ignore_ascii_case("escape") {
                if find_focused {
                    self.close_find(window, cx);
                } else {
                    self.cancel_rename_tab(window, cx);
                }
                cx.stop_propagation();
            }
            return;
        }
        let mods = event.keystroke.modifiers;
        if (event.prefer_character_input || event.keystroke.key.is_empty())
            && !mods.control
            && !mods.alt
            && !mods.platform
        {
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
        if !is_terminal_visible_in_ui(self.state.read(cx)) || runs_panel_command(keystroke, cx) {
            return false;
        }
        if keystroke.key.eq_ignore_ascii_case("escape")
            && (self.header_menu.take().is_some()
                || self.pending_paste.take().is_some()
                || std::mem::take(&mut self.find_open))
        {
            self.find_matches.clear();
            self.find_active_idx = 0;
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

        let wrote = {
            let Some(tab) = self.input_tab_mut() else {
                let typed = encode_keystroke_with_mode(keystroke, false);
                return typed.is_some() && self.keep_typed(typed);
            };
            let mods = keystroke.modifiers;
            if mods.shift
                && !mods.control
                && !mods.alt
                && !mods.platform
                && !tab.term.mode().contains(TermMode::ALT_SCREEN)
                && let Some(scroll) = match keystroke.key.as_str() {
                    "pageup" => Some(Scroll::PageUp),
                    "pagedown" => Some(Scroll::PageDown),
                    _ => None,
                }
            {
                tab.term.scroll_display(scroll);
                cx.notify();
                return true;
            }

            let app_cursor = tab.term.mode().contains(TermMode::APP_CURSOR);
            let Some(bytes) = encode_keystroke_with_mode(keystroke, app_cursor) else {
                return false;
            };
            tab.term.selection = None;
            if tab.term.grid().display_offset() > 0 {
                tab.term.scroll_display(Scroll::Bottom);
                cx.notify();
            }
            tab.pty.write_bytes(bytes)
        };
        if !wrote {
            self.notify_input_buffer_full(cx);
        }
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
        if let Some(text) = item.text().filter(|text| !text.is_empty()) {
            self.paste_text_with_guard(&text, cx);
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
        self.write_committed_text(text, cx);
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
        let tab = self.active_tab()?;
        let geom = self.viewport_geom.get();
        let grid = tab.term.grid();
        let cursor = grid.cursor.point;
        let row = (cursor.line.0 + grid.display_offset() as i32).max(0) as f32;
        let col = cursor.column.0 as f32;
        Some(Bounds::new(
            Point::new(
                element_bounds.origin.x + px(VIEWPORT_PAD_X + col * geom.cell_width),
                element_bounds.origin.y + px(VIEWPORT_PAD_Y + row * geom.line_height),
            ),
            Size::new(px(geom.cell_width), px(geom.line_height)),
        ))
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
