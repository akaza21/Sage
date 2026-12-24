use gpui::{Context, Window};
use sage_domain::chat::WorkbenchWindowMode;

use super::WorkbenchView;
use super::keybindings::{CloseEditorTab, OpenMenuBar, ToggleWindowMode};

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
