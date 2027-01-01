use std::path::Path;

use alacritty_terminal::grid::{Dimensions as _, Scroll};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::{ClearMode, Handler as _};
use gpui::{Action, ClickEvent, Context, Window};
use sage_core::win32_path::simplified;
use sage_domain::chat::WorkbenchWindowMode;
use sage_host_protocol::id::{HostId, HostScoped, RemoteOsKind};

use crate::runtime::BackendRuntime;
use crate::state::{PendingTerminalCommand, RightPaneLens};

use super::ansi::SCROLLBACK_HISTORY;
use super::session::TerminalTab;
use super::session_title::format_pending_command_for_shell;
use super::{BottomPanelTab, TerminalDock};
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
        let cleared = self
            .pty
            .as_ref()
            .map_or(0, |pty| pty.take_cleared_rows(scrolled_off));
        if cleared > 0 {
            let grid = self.term.grid_mut();
            grid.update_history(scrolled_off - cleared);
            grid.update_history(SCROLLBACK_HISTORY);
        }
    }
}

impl TerminalDock {
    pub(super) fn terminal_on_top(&self, cx: &gpui::App) -> bool {
        self.active_panel_tab == BottomPanelTab::Terminal
            || self.state.read(cx).window_mode == WorkbenchWindowMode::Agent
    }

    pub(super) fn active_host_id(&self) -> HostId {
        self.project_authority.active_host_id()
    }

    pub(super) fn active_project_key(&self) -> String {
        self.project_authority.active_project_key()
    }

    pub(super) fn active_shell_is_starting(&self) -> bool {
        self.active_tab_id()
            .is_some_and(|id| self.registry.is_starting(id))
    }

    pub(super) fn active_tab(&self) -> Option<&TerminalTab> {
        self.sessions.get(&self.active_tab_id()?)
    }

    pub(super) fn active_tab_mut(&mut self) -> Option<&mut TerminalTab> {
        let id = self.active_tab_id()?;
        self.sessions.get_mut(&id)
    }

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
            self.active_panel_tab = BottomPanelTab::Terminal;
            self.output_feed = None;
            self.sync_problems_active(cx);
        }
        match (command, self.active_tab_id()) {
            (TerminalCommand::New, _) => {
                self.active_panel_tab = BottomPanelTab::Terminal;
                self.output_feed = None;
                self.spawn_session(None, true, cx);
                self.state
                    .update(cx, |state, cx| state.show_editor_panel(cx));
                self.sync_problems_active(cx);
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

    pub(crate) fn auto_start_session(&mut self, focus_after: bool, cx: &mut Context<Self>) {
        const MAX_AUTO_STARTED_TERMINALS: usize = 8;
        let scope_key = self.project_authority.active_scope_key();
        if self.auto_started_projects.contains(&scope_key)
            || self
                .registry
                .project_count_for_host(scope_key.host_id, &scope_key.value)
                > 0
            || self.registry.total_count() >= MAX_AUTO_STARTED_TERMINALS
        {
            return;
        }
        self.auto_started_projects.insert(scope_key);
        self.spawn_session(None, focus_after, cx);
    }

    pub(crate) fn open_tab(&mut self, cx: &mut Context<Self>) {
        self.spawn_session(None, true, cx);
        cx.notify();
    }

    pub(crate) fn select_tab(
        &mut self,
        tab_id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let host_id = self.active_host_id();
        let project = self.active_project_key();
        if self.registry.select_tab_for_host(host_id, &project, tab_id) {
            self.close_popups();
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub(super) fn close_popups(&mut self) {
        self.header_menu = None;
        self.context_menu_pos = None;
        self.pending_paste = None;
    }

    pub(crate) fn close_tab(&mut self, tab_id: usize, cx: &mut Context<Self>) {
        if self.registry.close_tab(tab_id).is_none() {
            return;
        }
        self.sleepable_tabs.remove(&tab_id);
        self.pending_tab_commands.remove(&tab_id);
        let follow_up = self
            .sessions
            .remove(&tab_id)
            .and_then(|mut tab| tab.follow_up.take());
        let host_id = self.active_host_id();
        let project = self.active_project_key();
        if self
            .registry
            .tabs_outside_host(host_id, &project)
            .is_empty()
        {
            self.header_menu = None;
        }
        self.context_menu_pos = None;
        self.pending_paste = None;
        self.status = None;
        if let Some(follow_up) = follow_up {
            self.state.update(cx, |state, cx| {
                state.finish_harness_terminal_command(follow_up, cx);
            });
        }
        if self.registry.project_count_for_host(host_id, &project) == 0 {
            self.state.update(cx, |state, cx| {
                if state.window_mode != WorkbenchWindowMode::Agent {
                    state.terminal_open = false;
                    cx.notify();
                } else if state.right_pane_tabs.contains(&RightPaneLens::Terminal)
                    || state.right_pane_lens == RightPaneLens::Terminal
                {
                    state.close_right_pane_tab(RightPaneLens::Terminal, cx);
                }
            });
        }
        cx.notify();
    }

    pub(super) fn close_tabs_of_other_projects(&mut self, cx: &mut Context<Self>) {
        let host_id = self.active_host_id();
        let project = self.active_project_key();
        let others = self.registry.tabs_outside_host(host_id, &project);
        let others: Vec<_> = others.iter().map(|slot| slot.tab_id).collect();
        for tab_id in others {
            self.registry.close_tab(tab_id);
            self.sleepable_tabs.remove(&tab_id);
            self.pending_tab_commands.remove(&tab_id);
            self.sessions.remove(&tab_id);
        }
        self.auto_started_projects
            .retain(|scope| scope.host_id == host_id && scope.value == project);
        self.header_menu = None;
        self.status = None;
        cx.notify();
    }

    pub(super) fn reap_project_sessions(
        &mut self,
        host_id: HostId,
        project_id: &str,
        runtime: &BackendRuntime,
    ) {
        for tab_id in self.registry.reap_project_for_host(host_id, project_id) {
            self.sleepable_tabs.remove(&tab_id);
            self.pending_tab_commands.remove(&tab_id);
            self.sessions.remove(&tab_id);
        }
        self.known_project_roots
            .remove(&HostScoped::new(host_id, project_id.to_owned()));
        runtime.close_terminal_project(host_id, project_id);
    }

    pub(super) fn reap_disconnected_host(&mut self, host_id: HostId) {
        for tab_id in self.registry.reap_host(host_id) {
            self.sleepable_tabs.remove(&tab_id);
            self.pending_tab_commands.remove(&tab_id);
            self.sessions.remove(&tab_id);
        }
        self.auto_started_projects
            .retain(|scope| scope.host_id != host_id);
        self.known_project_roots
            .retain(|scope, _| scope.host_id != host_id);
    }

    pub(super) fn reap_disconnected_remote_hosts(&mut self, runtime: &BackendRuntime) {
        for remote_iid in self.registry.remote_hosts_with_tabs() {
            if !runtime.is_remote_host_connected(remote_iid)
                && matches!(
                    runtime.host_connection_state(&remote_iid.to_string()),
                    sage_host_protocol::route::HostConnectionState::Disconnected
                )
            {
                self.reap_disconnected_host(HostId::Remote(remote_iid));
            }
        }
    }

    pub(crate) fn is_in_folder(
        &self,
        host_id: HostId,
        folder: &Path,
        project_ids: &[String],
    ) -> bool {
        let folder = simplified(folder);
        let mut tabs = self.sessions.values();
        project_ids
            .iter()
            .any(|id| self.registry.project_count_for_host(host_id, id) > 0)
            || tabs.any(|tab| {
                let shell_folder = tab
                    .cwd
                    .as_ref()
                    .filter(|_| !tab.ended && tab.host_id == host_id);
                shell_folder
                    .is_some_and(|shell| simplified(Path::new(shell.as_str())).starts_with(&folder))
            })
    }

    pub(crate) fn active_tab_id(&self) -> Option<usize> {
        self.registry
            .active_tab_id_for_host(self.active_host_id(), &self.active_project_key())
    }

    pub(crate) fn clear_active(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            tab.term.selection = None;
            tab.local_echo.reset();
            if !tab.term.mode().contains(TermMode::ALT_SCREEN) {
                let prompt = tab.term.line_search_left(tab.term.grid().cursor.point);
                let above = usize::try_from(prompt.line.0).unwrap_or_default();
                if cfg!(windows) && tab.host_id.is_local() {
                    tab.term.grid_mut().reset_region(..prompt.line);
                    if let Some(pty) = tab.pty.as_ref() {
                        pty.clear_at_prompt(above);
                    }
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

    pub(super) fn scroll_to_bottom(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            tab.term.scroll_display(Scroll::Bottom);
            cx.notify();
        }
    }

    pub(super) fn run_pending_command(
        &mut self,
        pending: PendingTerminalCommand,
        cx: &mut Context<Self>,
    ) {
        if pending.command.trim().is_empty() {
            return;
        }
        self.pending_focus = true;
        if let Some(tab) = self.active_tab_mut().filter(|tab| !tab.ended) {
            let formatted = format_pending_command_for_shell(
                &pending,
                Some(&tab.shell_path),
                tab.os_kind == RemoteOsKind::Windows,
            );
            if pending.follow_up.is_some() {
                tab.follow_up = pending.follow_up;
            }
            self.send_input(format!("{formatted}\r").into_bytes(), cx);
            cx.notify();
        } else {
            self.spawn_pending_session(pending, true, cx);
        }
    }

    pub(super) fn send_input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if let Some(tab_id) = self.active_tab_id() {
            self.mark_tab_used(tab_id);
        }
        if let Some(tab) = self.input_tab_mut()
            && tab.term.grid().display_offset() > 0
        {
            tab.term.scroll_display(Scroll::Bottom);
            cx.notify();
        }
        self.write_to_program(bytes, cx);
    }

    pub(super) fn write_to_program(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        if let Some(tab_id) = self.active_tab_id() {
            self.mark_tab_used(tab_id);
        }
        let echoed = self.record_local_echo_input(&bytes, cx);
        if let Some(tab) = self.input_tab_mut()
            && tab.pty.as_ref().is_some_and(|pty| !pty.write_bytes(bytes))
        {
            tab.local_echo.reset();
            toast(&self.state, "Terminal input buffer full", true, cx);
            cx.notify();
        } else if echoed {
            cx.notify();
        }
    }

    pub(crate) fn show_problems(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_panel_tab = super::BottomPanelTab::Problems;
        self.output_feed = None;
        self.pending_focus = false;
        self.state
            .update(cx, |state, cx| state.show_editor_panel(cx));
        self.sync_problems_active(cx);
        self.focus_panel_soon(window, cx);
        cx.notify();
    }

    pub(super) fn show_terminal(&mut self, cx: &mut Context<Self>) {
        self.active_panel_tab = super::BottomPanelTab::Terminal;
        self.output_feed = None;
        self.pending_focus = true;
        self.sync_problems_active(cx);
        let st = self.state.read(cx);
        if super::open_project(st).is_some()
            || st.window_mode != sage_domain::chat::WorkbenchWindowMode::Agent
        {
            self.auto_start_session(true, cx);
        }
        cx.notify();
    }

    pub(super) fn sync_problems_active(&self, cx: &mut Context<Self>) {
        let st = self.state.read(cx);
        let active = st.window_mode == sage_domain::chat::WorkbenchWindowMode::Editor
            && st.terminal_open
            && self.active_panel_tab == super::BottomPanelTab::Problems;
        self.problems.update(cx, |p, cx| p.set_active(active, cx));
    }

    pub(crate) fn focus_handle(&self) -> gpui::FocusHandle {
        self.focus_handle.clone()
    }

    pub(crate) fn has_focus(&self, window: &gpui::Window, cx: &gpui::App) -> bool {
        window
            .focused(cx)
            .is_some_and(|focused| self.is_focus_handle(&focused, cx))
    }

    pub(crate) fn is_focus_handle(&self, handle: &gpui::FocusHandle, cx: &gpui::App) -> bool {
        use gpui::Focusable as _;
        self.focus_handle == *handle
            || self.output.focus_handle(cx) == *handle
            || self.problems.focus_handle(cx) == *handle
    }
}
