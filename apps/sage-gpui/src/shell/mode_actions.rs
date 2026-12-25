use gpui::{App, Context, Entity, FocusHandle, Window};
use sage_domain::chat::WorkbenchWindowMode;

use super::WorkbenchView;
use super::keybindings::{CloseEditorTab, OpenMenuBar, ToggleWindowMode};
use super::tray::TrayController;
use crate::agent::ChatPane;

impl WorkbenchView {
    pub(super) fn on_toggle_mode(
        &mut self,
        _: &ToggleWindowMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.update(cx, |s, cx| {
            let next = match s.window_mode {
                WorkbenchWindowMode::Agent => WorkbenchWindowMode::Editor,
                WorkbenchWindowMode::Surface | WorkbenchWindowMode::Editor => {
                    WorkbenchWindowMode::Agent
                }
            };
            s.set_window_mode(next, cx);
        });
    }

    pub(super) fn show_active_turns_in_tray(
        &mut self,
        turn_sig: (u64, u64, usize),
        cx: &Context<Self>,
    ) {
        if std::mem::replace(&mut self.last_tray_turn_sig, turn_sig) == turn_sig {
            return;
        }
        let active = self.state.read(cx).active_turn_count();
        if std::mem::replace(&mut self.last_tray_active_turns, active) != active
            && let Some(tray) = cx.try_global::<TrayController>()
        {
            tray.0.update_active_turns(active);
        }
    }

    pub(super) fn switch_mode(&self, mode: WorkbenchWindowMode, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.set_window_mode(mode, cx));
    }

    pub(super) fn on_open_menu_bar(
        &mut self,
        _: &OpenMenuBar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        let covered = state.overlay.is_some() || state.lightbox.is_some();
        if state.window_mode == WorkbenchWindowMode::Editor && !covered {
            self.editor_menus
                .update(cx, |menus, cx| menus.toggle(window, cx));
        }
    }

    pub(super) fn on_close_editor_tab(
        &mut self,
        _: &CloseEditorTab,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.read(cx).window_mode == WorkbenchWindowMode::Editor {
            self.editor_view.update(cx, |e, cx| e.close_active_tab(cx));
        }
    }

    pub(super) fn visible_agent_chat(&self, cx: &App) -> Option<Entity<ChatPane>> {
        let state = self.state.read(cx);
        let shows_chat = state.window_mode == WorkbenchWindowMode::Agent
            && state.subagent_stack.is_empty()
            && !(state.right_pane_open && state.right_pane_expanded);
        shows_chat.then(|| self.agent_view.read(cx).active_pane(cx).clone())
    }

    pub(super) fn request_to_focus(&self, cx: &mut Context<Self>) -> Option<FocusHandle> {
        let pane = self.visible_agent_chat(cx)?;
        pane.update(cx, |pane, cx| pane.request_focus(cx))
    }

    pub(super) fn focus_saved_or_root(
        &mut self,
        saved: Option<FocusHandle>,
        terminal_open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = saved.unwrap_or_else(|| self.focus_handle.clone());
        if !terminal_open && self.terminal_dock.read(cx).is_focus_handle(&target, cx) {
            self.restore_focus_before_terminal(window, cx);
        } else {
            window.focus(&target, cx);
        }
    }
}
