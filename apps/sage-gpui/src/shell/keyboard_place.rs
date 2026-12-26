use gpui::{App, Context, FocusHandle, Window};
use sage_domain::chat::WorkbenchWindowMode::{self, Agent, Editor, Surface};

use super::WorkbenchView;
use crate::editor::{SIDE_BAR_KEY_CONTEXT, SaveFile};
use crate::state::{ActiveOverlay, WorkbenchState};

pub(super) struct LeftPlace {
    level: WorkbenchWindowMode,
    shown: Option<String>,
    keyboard: FocusHandle,
}

fn shown_in(level: WorkbenchWindowMode, state: &WorkbenchState) -> Option<String> {
    match level {
        Surface => Some(format!("{:?}", state.surface_page)),
        Agent => state.active_chat_id.clone(),
        Editor => state.active_editor_tab_id.clone(),
    }
}

impl WorkbenchView {
    pub(super) fn keep_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus_handle.contains_focused(window, cx) {
            window.focus(&self.focus_handle, cx);
        }
    }

    pub(super) fn replace_lost_place(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let left = self.left_place(self.last_focus.mode, cx);
        let returned = left.is_some() && left == window.focused(cx);
        let lost_in = window.focus_lost_restore_target(cx);
        let right_pane = self.agent_view.read(cx).right_pane().clone();
        self.keep_keyboard(window, cx);
        if let Some(place) = lost_in.filter(|it| right_pane.read(cx).holds(it, window)) {
            cx.defer_in(window, move |this, window, cx| {
                if this.focus_handle.is_focused(window) {
                    right_pane.update(cx, |pane, cx| pane.take_keyboard(&place, window, cx));
                }
            });
        } else if returned && let Some(place) = self.usual_place(cx) {
            cx.defer_in(window, move |_, window, cx| window.focus(&place, cx));
        }
    }

    pub(super) fn give_first_keyboard(
        root: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(root, cx);
        cx.defer_in(window, |this, window, cx| {
            if this.focus_handle.is_focused(window)
                && let Some(place) = this.usual_place(cx)
            {
                window.focus(&place, cx);
            }
        });
    }

    pub(super) fn usual_place(&self, cx: &App) -> Option<FocusHandle> {
        let state = self.state.read(cx);
        if state.overlay.is_some() || state.lightbox.is_some() || state.chat_find_open {
            return None;
        }
        let in_surface = || self.surface_view.read(cx).composer_focus(cx);
        self.visible_agent_chat(cx)
            .map(|pane| pane.read(cx).composer_focus(cx))
            .or_else(in_surface)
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

    pub(super) fn remember_place(
        &mut self,
        level: WorkbenchWindowMode,
        keyboard: Option<FocusHandle>,
        cx: &App,
    ) {
        let shown = shown_in(level, self.state.read(cx));
        self.left_at.retain(|place| place.level != level);
        let keyboard = keyboard.filter(|handle| *handle != self.focus_handle);
        self.left_at.extend(keyboard.map(|keyboard| LeftPlace {
            level,
            shown,
            keyboard,
        }));
    }

    pub(super) fn left_place(&self, level: WorkbenchWindowMode, cx: &App) -> Option<FocusHandle> {
        let shown = shown_in(level, self.state.read(cx));
        let mut places = self.left_at.iter();
        let place = places.find(|place| place.level == level && place.shown == shown)?;
        Some(place.keyboard.clone())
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
