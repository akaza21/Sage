//! Terminal tab operations: selection, close, reaping, clear, scroll, and command dispatch.

use std::path::Path;

use alacritty_terminal::grid::Scroll;
use gpui::{Action, ClickEvent, Context, Entity, Window};
use sage_core::win32_path::simplified;
use sage_domain::chat::WorkbenchWindowMode;
use sage_host_protocol::id::{HostId, HostScoped};

use crate::runtime::BackendRuntime;
use crate::state::{RightPaneLens, WorkbenchState};

use super::TerminalDock;
use super::header_menu::HeaderMenu;
use super::is_terminal_visible_in_ui;
use super::registry::TerminalCapacityError;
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

impl TerminalDock {
    pub(super) fn sync_from_workbench_state(
        &mut self,
        state: &Entity<WorkbenchState>,
        cx: &mut Context<Self>,
    ) {
        let (visible, has_pending_cmd, active_host, active_pid, active_roots, live_ids, runtime) = {
            let s = state.read(cx);
            let ap = s.active_project.as_ref().filter(|p| !p.roots.is_empty());
            let pid = ap.map(|p| p.id.clone());
            let roots = ap.map(|p| p.roots.iter().map(|r| r.id.clone()).collect::<Vec<_>>());
            let mut live: Vec<String> = s.all_chat_containers().map(|p| p.id.clone()).collect();
            if let Some(ref p) = pid {
                live.push(p.clone());
            }
            (
                is_terminal_visible_in_ui(s),
                s.pending_terminal_command.is_some(),
                s.active_host_id(),
                pid,
                roots,
                live,
                s.runtime.clone(),
            )
        };
        let project_switched = self
            .project_authority
            .sync_host_project(active_host, active_pid.as_deref())
            .is_some();
        if project_switched {
            self.pending_focus = false;
            self.status = None;
            self.header_menu = None;
            self.context_menu_pos = None;
            self.pending_paste = None;
        }
        if let (Some(pid), Some(roots)) = (active_pid.as_deref(), active_roots) {
            let key = HostScoped::new(active_host, pid.to_owned());
            if self
                .known_project_roots
                .get(&key)
                .is_some_and(|p| p != &roots)
            {
                let _ = self.project_authority.reload_host_project(active_host, pid);
                self.reap_project_sessions(active_host, pid, &runtime);
            }
            self.known_project_roots.insert(key, roots);
        }
        for removed in self
            .project_authority
            .reconcile_live_host_projects(active_host, &live_ids)
        {
            self.auto_started_projects
                .remove(&HostScoped::new(active_host, removed.as_str().to_owned()));
            self.reap_project_sessions(active_host, removed.as_str(), &runtime);
        }
        if has_pending_cmd
            && let Some(pending) = state.update(cx, |s, _| s.pending_terminal_command.take())
        {
            self.run_command(pending.command, cx);
        }
        let mode = state.read(cx).window_mode;
        let is_agent = mode == WorkbenchWindowMode::Agent;
        if mode != WorkbenchWindowMode::Editor && self.last_mode == WorkbenchWindowMode::Editor {
            self.leave_editor_mode(visible);
        }
        self.last_mode = mode;
        if visible && (!self.was_visible || project_switched) {
            let focus_after = !project_switched && !self.output_on_top();
            if active_pid.is_some() || !is_agent {
                self.auto_start_session_for_active_project(focus_after, cx);
            }
            if focus_after {
                self.pending_focus = true;
            }
        }
        if !visible || is_agent {
            self.output_feed = None;
        }
        if !visible && self.was_visible {
            self.pending_focus = false;
            self.context_menu_pos = None;
            self.header_menu = None;
            self.pending_paste = None;
            self.find_matches.clear();
        }
        self.was_visible = visible;
        cx.notify();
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
        let scoped_key = self.project_authority.active_scope_key();
        if !self.auto_started_projects.insert(scoped_key) {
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
        let host_id = self.active_host_id();
        let active_key = self.active_project_key();
        if self.registry.project_count_for_host(host_id, &active_key) == 0 {
            if self.registry.can_spawn_for_host(host_id, &active_key)
                == Err(TerminalCapacityError::GlobalLimit)
            {
                self.reap_oldest_exited_background_session(host_id, &active_key);
            }
            match self.registry.can_spawn_for_host(host_id, &active_key) {
                Ok(()) => self.spawn_session(None, focus_after, cx),
                Err(cap) => {
                    if allow_cap_menu
                        && cap == TerminalCapacityError::GlobalLimit
                        && !self
                            .registry
                            .other_project_tabs_for_host(host_id, &active_key)
                            .is_empty()
                    {
                        self.header_menu = Some(HeaderMenu::OtherProjects);
                    }
                    self.status = Some(super::TerminalStatus::Error(cap.message().to_owned()));
                }
            }
        }
    }

    pub(crate) fn open_or_spawn_tab(&mut self, spawn_new: bool, cx: &mut Context<Self>) {
        let host_id = self.active_host_id();
        let active_key = self.active_project_key();
        if self.registry.project_count_for_host(host_id, &active_key) == 0 || spawn_new {
            if self
                .registry
                .can_spawn_for_host(host_id, &active_key)
                .is_ok()
                || self.reap_oldest_exited_background_session(host_id, &active_key)
            {
                self.spawn_session(None, true, cx);
                return;
            }
            if self.registry.project_count_for_host(host_id, &active_key) == 0 {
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
        let host_id = self.active_host_id();
        let project_key = self.active_project_key();
        if self
            .registry
            .select_tab_for_host(host_id, &project_key, tab_id)
        {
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
        let host_id = self.active_host_id();
        let active_key = self.active_project_key();
        if self
            .registry
            .other_project_tabs_for_host(host_id, &active_key)
            .is_empty()
        {
            self.header_menu = None;
        }
        self.context_menu_pos = None;
        self.pending_paste = None;
        self.status = None;
        if self.registry.project_count_for_host(host_id, &active_key) == 0 {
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
        let host_id = self.active_host_id();
        let active_key = self.active_project_key();
        let others = self
            .registry
            .other_project_tabs_for_host(host_id, &active_key);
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

    pub(super) fn reap_oldest_exited_background_session(
        &mut self,
        host_id: HostId,
        active_key: &str,
    ) -> bool {
        let Some(tab_id) = self
            .registry
            .reap_oldest_exited_background_for_host(host_id, active_key)
        else {
            return false;
        };
        if let Some(tab) = self.sessions.remove(&tab_id) {
            tab.pty.close();
        }
        true
    }

    pub(super) fn reap_project_sessions(
        &mut self,
        host_id: HostId,
        project_id: &str,
        runtime: &BackendRuntime,
    ) {
        for tab_id in self.registry.reap_project_for_host(host_id, project_id) {
            if let Some(tab) = self.sessions.remove(&tab_id) {
                tab.pty.close();
            }
        }
        self.known_project_roots
            .remove(&HostScoped::new(host_id, project_id.to_owned()));
        runtime.close_terminal_project(host_id, project_id);
    }

    pub(crate) fn is_in_folder(&self, folder: &Path, project_ids: &[String]) -> bool {
        let folder = simplified(folder);
        let mut tabs = self.sessions.values();
        project_ids
            .iter()
            .any(|id| self.registry.project_count_for_host(HostId::Local, id) > 0)
            || tabs.any(|tab| {
                let shell_folder = tab
                    .cwd
                    .as_ref()
                    .filter(|_| !tab.ended && tab.host_id.is_local());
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
            tab.parser.advance(&mut tab.term, b"\x1b[2J\x1b[3J\x1b[H");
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
