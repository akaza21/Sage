use gpui::{Context, FocusHandle, Window};
use sage_domain::chat::WorkbenchWindowMode::Editor;

use super::WorkbenchView;
use crate::editor::{SIDE_BAR_KEY_CONTEXT, SaveFile};
use crate::state::ActiveOverlay;

pub(super) struct EditorPlace {
    tab_id: Option<String>,
    keyboard: FocusHandle,
}

impl WorkbenchView {
    pub(super) fn keep_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_handle.contains_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        }
    }

    pub(super) fn restore_focus_before_terminal(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self
            .focus_before_terminal
            .take()
            .filter(|handle| *handle != self.focus_handle && handle.is_rendered(window));
        if let Some(handle) = before {
            window.focus(&handle, cx);
        } else {
            window.blur(cx);
            self.restore_focus_after_popover(window, cx);
        }
    }

    pub(super) fn leave_side_bar(&self, window: &Window, cx: &mut Context<Self>) -> bool {
        let mut places = window.context_stack().into_iter();
        let is_there = places.any(|place| place.contains(SIDE_BAR_KEY_CONTEXT));
        if is_there {
            self.editor_view
                .update(cx, |editor, cx| editor.return_to_text(cx));
        }
        is_there
    }

    pub(super) fn on_save_file(&mut self, _: &SaveFile, _: &mut Window, cx: &mut Context<Self>) {
        if self.state.read(cx).overlay != Some(ActiveOverlay::ConfirmQuit) {
            self.editor_view
                .update(cx, |editor, cx| editor.save_shown_file(cx));
        }
    }

    pub(super) fn remember_editor_place(
        &mut self,
        keyboard: Option<FocusHandle>,
        cx: &Context<Self>,
    ) {
        let tab_id = self.state.read(cx).active_editor_tab_id.clone();
        self.left_editor_at = keyboard.map(|keyboard| EditorPlace { tab_id, keyboard });
    }

    pub(super) fn take_editor_place(&mut self, cx: &Context<Self>) -> Option<FocusHandle> {
        let shown = &self.state.read(cx).active_editor_tab_id;
        let place = self.left_editor_at.take()?;
        (place.tab_id == *shown).then_some(place.keyboard)
    }

    pub(super) fn give_keyboard_to_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.defer_in(window, |this, window, cx| {
            let state = this.state.read(cx);
            let is_covered = state.overlay.is_some() || state.lightbox.is_some();
            if state.window_mode == Editor && !is_covered && this.focus_handle.is_focused(window) {
                this.state.update(cx, |state, cx| {
                    state.ask_editor_focus();
                    cx.notify();
                });
            }
        });
    }
}
