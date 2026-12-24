use gpui::{Context, Window};
use sage_domain::chat::WorkbenchWindowMode;

use super::WorkbenchView;
use super::keybindings::{CloseEditorTab, OpenMenuBar, ToggleWindowMode};
use super::tray::TrayController;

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
}
