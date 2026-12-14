//! Keyboard and global workbench action handlers for `WorkbenchView`.

use gpui::{Context, KeyDownEvent, Window};
use sage_domain::chat::WorkbenchWindowMode;

use super::WorkbenchView;
use super::keybindings::{
    DismissOverlay, FindInChat, NewChat, ToggleRightPane, ToggleSidebar, ToggleWindowMode,
};
use crate::state::ActiveOverlay;

impl WorkbenchView {
    pub(super) fn on_dismiss(
        &mut self,
        _: &DismissOverlay,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if crate::popover::PopoverDismissRegistry::dismiss_all(cx) {
            return;
        }
        let closed = self.state.update(cx, |s, cx| {
            if s.lightbox.take().is_some() {
                cx.notify();
                return true;
            }
            if s.overlay == Some(ActiveOverlay::Onboarding) {
                s.complete_onboarding(cx);
                return true;
            }
            if s.overlay == Some(ActiveOverlay::Overview) {
                s.dismiss_overview_for_active_turn(cx);
                return true;
            }
            if s.overlay.take().is_some() || s.active_subagent.take().is_some() {
                cx.notify();
                return true;
            }
            if s.chat_find_open {
                s.chat_find_open = false;
                cx.notify();
                return true;
            }
            false
        });
        if !closed {
            cx.propagate();
        }
    }

    pub(super) fn on_workbench_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mods = &event.keystroke.modifiers;
        let plain = !mods.control && !mods.alt && !mods.platform && !mods.function;
        if plain && self.state.read(cx).lightbox.is_some() {
            let delta = match event.keystroke.key.as_str() {
                "left" => -1,
                "right" => 1,
                _ => return,
            };
            self.state.update(cx, |s, cx| s.step_lightbox(delta, cx));
            cx.stop_propagation();
        }
    }

    pub(super) fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |s, cx| {
            s.sidebar_collapsed = !s.sidebar_collapsed;
            cx.notify();
        });
    }

    pub(super) fn on_toggle_overview(
        &mut self,
        _: &super::ToggleOverview,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |s, cx| {
            if s.overlay == Some(ActiveOverlay::Overview) {
                s.dismiss_overview_for_active_turn(cx);
            } else if s.window_mode == WorkbenchWindowMode::Agent {
                s.overlay = Some(ActiveOverlay::Overview);
                cx.notify();
            }
        });
    }

    pub(super) fn on_toggle_right_pane(
        &mut self,
        _: &ToggleRightPane,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |s, cx| {
            if s.window_mode == WorkbenchWindowMode::Agent {
                let next = !s.right_pane_open;
                s.set_right_pane(next, false, cx);
            }
        });
    }

    pub(super) fn on_toggle_mode(
        &mut self,
        _: &ToggleWindowMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |s, cx| {
            let next = match s.window_mode {
                WorkbenchWindowMode::Agent => WorkbenchWindowMode::Editor,
                WorkbenchWindowMode::Editor => WorkbenchWindowMode::Agent,
            };
            s.set_window_mode(next, cx);
        });
    }

    pub(super) fn on_new_chat(&mut self, _: &NewChat, _: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.create_projectless_new_chat(cx);
        });
    }

    pub(super) fn on_find_in_chat(
        &mut self,
        _: &FindInChat,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let handled = self.state.update(cx, |s, cx| {
            if s.window_mode == WorkbenchWindowMode::Agent {
                s.chat_find_open = !s.chat_find_open;
                cx.notify();
                true
            } else {
                false
            }
        });
        if !handled {
            cx.propagate();
        }
    }

    pub(super) fn open_overlay(&mut self, target: ActiveOverlay, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| {
            s.overlay = Some(target);
            cx.notify();
        });
    }
}
