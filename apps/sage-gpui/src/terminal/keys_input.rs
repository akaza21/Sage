//! Terminal keyboard, paste, and multi-line paste guard handlers (`T5`, `A3`, `A8`).

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use gpui::{Context, Focusable as _, Window};

use super::TerminalDock;
use super::is_terminal_visible_in_ui;
use super::selection::needs_multiline_paste_guard;
use super::vt_keys::{
    encode_keystroke_with_mode, is_copy_shortcut, is_find_shortcut, is_paste_shortcut,
    is_toggle_dock_shortcut, wrap_bracketed_paste,
};

impl TerminalDock {
    pub(super) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|t| !t.is_empty())
        else {
            return;
        };
        let Some(tab) = self.active_tab() else {
            return;
        };
        let bracketed = tab.term.mode().contains(TermMode::BRACKETED_PASTE);
        if needs_multiline_paste_guard(&text, bracketed) {
            self.pending_paste = Some(text);
            cx.notify();
            return;
        }
        self.write_paste_text(&text, cx);
    }

    pub(super) fn confirm_pending_paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.pending_paste.take() {
            self.write_paste_text(&text, cx);
            cx.notify();
        }
    }

    fn write_paste_text(&mut self, text: &str, cx: &mut Context<Self>) {
        let wrote = {
            let Some(tab) = self.active_tab_mut() else {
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

    pub(super) fn write_active_bytes(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let wrote = match self.active_tab_mut() {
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
        if self.handle_keystroke(&event.keystroke, cx) {
            cx.stop_propagation();
        }
    }

    pub(super) fn handle_keystroke(
        &mut self,
        keystroke: &gpui::Keystroke,
        cx: &mut Context<Self>,
    ) -> bool {
        if !is_terminal_visible_in_ui(self.state.read(cx)) || is_toggle_dock_shortcut(keystroke) {
            return false;
        }
        if keystroke.key.eq_ignore_ascii_case("escape")
            && (self.context_menu_pos.take().is_some()
                || std::mem::take(&mut self.other_projects_menu_open)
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
            let Some(tab) = self.active_tab_mut() else {
                return false;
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
