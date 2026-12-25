//! Terminal tab operations: selection, close, reaping, clear, scroll, and command dispatch.

use std::path::Path;

use alacritty_terminal::grid::{Dimensions as _, Scroll};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{ClearMode, Handler as _};
use gpui::{Action, ClickEvent, Context, Window};
use sage_acp_protocol::contract::SageProjectId;
use sage_core::win32_path::simplified;
use sage_domain::chat::WorkbenchWindowMode;

use crate::runtime::BackendRuntime;
use crate::state::RightPaneLens;

use super::TerminalDock;
use super::ansi::SCROLLBACK_HISTORY;
use super::header_menu::HeaderMenu;
use super::registry::TerminalCapacityError;
use super::session::TerminalTab;
use crate::ui::toast;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Action)]
#[action(namespace = sage_terminal, no_json)]
pub enum TerminalCommand {
    New,
    Clear,
    Kill,
    Rename,
    MoveUp,
    MoveDown,
}

impl TerminalTab {
    pub(super) fn drop_cleared_rows(&mut self) {
        let scrolled_off = self.term.history_size();
        let cleared = self.pty.take_cleared_rows(scrolled_off);
        if cleared > 0 {
            let grid = self.term.grid_mut();
            grid.update_history(scrolled_off - cleared);
            grid.update_history(SCROLLBACK_HISTORY);
        }
    }
}

impl TerminalDock {
    pub(crate) fn run_terminal_command(
        &mut self,
        command: &TerminalCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = self.state.read(cx);
        if state.window_mode != WorkbenchWindowMode::Editor {
            return;
        }
        let is_open = state.terminal_open;
        if is_open {
            self.output_feed = None;
        }
        match (command, self.active_tab_id()) {
            (TerminalCommand::New, _) => {
                self.spawn_session(None, true, cx);
                self.state
                    .update(cx, |state, cx| state.show_editor_panel(cx));
            }
            _ if !is_open => {}
            (TerminalCommand::Clear, _) => self.clear_active(cx),
            (TerminalCommand::Kill, Some(tab_id)) => {
                self.renaming_tab = None;
                self.close_tab(tab_id, cx);
                self.pending_focus = self.active_tab_id().is_some();
            }
            (TerminalCommand::Rename, Some(tab_id)) => {
                self.start_rename_tab(tab_id, window, cx);
            }
            (TerminalCommand::MoveUp, Some(tab_id)) => self.move_tab(tab_id, false, cx),
            (TerminalCommand::MoveDown, Some(tab_id)) => self.move_tab(tab_id, true, cx),
            (_, None) => {}
        }
    }

    pub(super) fn kill_clicked_tab(
        &mut self,
        tab_id: usize,
        click: &ClickEvent,
        cx: &mut Context<Self>,
    ) {
        if click.click_count() < 2 {
            self.close_tab(tab_id, cx);
        }
    }

    pub(crate) fn auto_start_session_for_active_project(
        &mut self,
        focus_after: bool,
        cx: &mut Context<Self>,
    ) {
        let active_key = self.active_project_key();
        if !self.auto_started_projects.insert(active_key) {
            return;
        }
        self.ensure_session_for_active_project(focus_after, false, cx);
    }

    pub(crate) fn ensure_session_for_active_project(
        &mut self,
        focus_after: bool,
        allow_cap_menu: bool,
        cx: &mut Context<Self>,
    ) {
        let active_key = self.active_project_key();
        if self.registry.project_count(&active_key) == 0 {
            if self.registry.can_spawn_for(&active_key) == Err(TerminalCapacityError::GlobalLimit) {
                self.reap_oldest_exited_background_session(&active_key);
            }
            match self.registry.can_spawn_for(&active_key) {
                Ok(()) => self.spawn_session(None, focus_after, cx),
                Err(cap) => {
                    if allow_cap_menu
                        && cap == TerminalCapacityError::GlobalLimit
                        && !self.registry.other_project_tabs(&active_key).is_empty()
                    {
                        self.header_menu = Some(HeaderMenu::OtherProjects);
                    }
                    self.status = Some(super::TerminalStatus::Error(cap.message().to_owned()));
                }
            }
        }
    }

    pub(crate) fn open_or_spawn_tab(&mut self, spawn_new: bool, cx: &mut Context<Self>) {
        let active_key = self.active_project_key();
        if self.registry.project_count(&active_key) == 0 || spawn_new {
            if self.registry.can_spawn_for(&active_key).is_ok()
                || self.reap_oldest_exited_background_session(&active_key)
            {
                self.spawn_session(None, true, cx);
                return;
            }
            if self.registry.project_count(&active_key) == 0 {
                self.ensure_session_for_active_project(true, true, cx);
                return;
            }
        }
        self.pending_focus = true;
        cx.notify();
    }

    pub(crate) fn select_tab_by_id(
        &mut self,
        tab_id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_tab(tab_id, window, cx);
    }

    pub(crate) fn close_tab_by_id(&mut self, tab_id: usize, cx: &mut Context<Self>) {
        self.close_tab(tab_id, cx);
    }

    pub(super) fn select_tab(
        &mut self,
        tab_id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_key = self.active_project_key();
        if self.registry.select_tab(&project_key, tab_id) {
            self.header_menu = None;
            self.context_menu_pos = None;
            self.pending_paste = None;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub(super) fn close_tab(&mut self, tab_id: usize, cx: &mut Context<Self>) {
        if self.registry.close_tab(tab_id).is_none() {
            return;
        }
        if let Some(tab) = self.sessions.remove(&tab_id) {
            tab.pty.close();
        }
        let active_key = self.active_project_key();
        if self.registry.other_project_tabs(&active_key).is_empty() {
            self.header_menu = None;
        }
        self.context_menu_pos = None;
        self.pending_paste = None;
        self.status = None;
        if self.registry.project_count(&active_key) == 0 {
            self.state.update(cx, |s, cx| {
                if s.window_mode == WorkbenchWindowMode::Agent {
                    if s.right_pane_tabs.contains(&RightPaneLens::Terminal)
                        || s.right_pane_lens == RightPaneLens::Terminal
                    {
                        s.close_right_pane_tab(RightPaneLens::Terminal, cx);
                    }
                } else if s.terminal_open {
                    s.terminal_open = false;
                    cx.notify();
                }
            });
        }
        cx.notify();
    }

    pub(super) fn close_all_other_project_tabs(&mut self, cx: &mut Context<Self>) {
        let active_key = self.active_project_key();
        let others = self.registry.other_project_tabs(&active_key);
        for (tab_id, _, _, _) in others {
            if self.registry.close_tab(tab_id).is_some()
                && let Some(tab) = self.sessions.remove(&tab_id)
            {
                tab.pty.close();
            }
        }
        self.header_menu = None;
        self.status = None;
        cx.notify();
    }

    pub(super) fn reap_oldest_exited_background_session(&mut self, active_key: &str) -> bool {
        let Some(tab_id) = self.registry.reap_oldest_exited_background(active_key) else {
            return false;
        };
        if let Some(tab) = self.sessions.remove(&tab_id) {
            tab.pty.close();
        }
        true
    }

    pub(super) fn reap_project_sessions(&mut self, project_id: &str, runtime: &BackendRuntime) {
        for tab_id in self.registry.reap_project(project_id) {
            if let Some(tab) = self.sessions.remove(&tab_id) {
                tab.pty.close();
            }
        }
        self.known_project_roots.remove(project_id);
        if let Ok(pid) = SageProjectId::parse(project_id.to_owned()) {
            let _ = runtime.terminals().close_project(&pid);
        }
    }

    pub(crate) fn is_in_folder(&self, folder: &Path, project_ids: &[String]) -> bool {
        let folder = simplified(folder);
        let mut tabs = self.sessions.values();
        project_ids
            .iter()
            .any(|id| self.registry.project_count(id) > 0)
            || tabs.any(|tab| {
                let shell_folder = tab.cwd.as_deref().filter(|_| !tab.ended);
                shell_folder.is_some_and(|shell| simplified(shell).starts_with(&folder))
            })
    }

    pub(crate) fn active_tab_id(&self) -> Option<usize> {
        self.registry.active_tab_id(&self.active_project_key())
    }

    pub(crate) fn clear_active(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            tab.term.selection = None;
            if !tab.term.mode().contains(TermMode::ALT_SCREEN) {
                let prompt = tab.term.line_search_left(tab.term.grid().cursor.point);
                let above = usize::try_from(prompt.line.0).unwrap_or_default();
                if cfg!(windows) {
                    tab.term.grid_mut().reset_region(..prompt.line);
                    tab.pty.clear_at_prompt(above);
                } else {
                    tab.term.scroll_up(above);
                    tab.term.move_up(above);
                }
                tab.term.clear_screen(ClearMode::Saved);
            }
            tab.term.scroll_display(Scroll::Bottom);
            cx.notify();
        }
    }

    pub(super) fn notify_input_buffer_full(&self, cx: &mut Context<Self>) {
        toast(&self.state, "Terminal input buffer full", true, cx);
    }

    pub(super) fn scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            tab.term.scroll_display(Scroll::Bottom);
            cx.notify();
        }
    }

    pub(super) fn run_command(&mut self, command: String, cx: &mut Context<Self>) {
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return;
        }
        self.pending_focus = true;
        if let Some(tab) = self.input_tab_mut().filter(|t| !t.ended) {
            let mut payload = trimmed.as_bytes().to_vec();
            payload.push(b'\r');
            if tab.term.grid().display_offset() > 0 {
                tab.term.scroll_display(Scroll::Bottom);
            }
            if !tab.pty.write_bytes(payload) {
                self.notify_input_buffer_full(cx);
            }
            cx.notify();
            return;
        }
        self.spawn_session(Some(trimmed.to_owned()), true, cx);
    }
}
