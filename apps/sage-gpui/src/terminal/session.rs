use std::time::{Duration, Instant};

use alacritty_terminal::Term;
use alacritty_terminal::event::WindowSize;
use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::term::Config as TermConfig;
use alacritty_terminal::vte::ansi::Processor;
use gpui::{Context, Task};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::id::{HostId, RemoteOsKind, RemotePath};
use sage_terminal::OUTPUT_PAGE_BYTES;
use sage_workbench_store::EditorValue;

use super::ansi::SCROLLBACK_HISTORY;
use super::authority::HOME_TERMINAL_PROJECT_ID;
use super::cells::GridSize;
use super::events::{
    TerminalEventListener, TerminalUiEvent, admit_osc52_clipboard_write, friendly_shell_name,
};
use super::links::RemoteOsc7Scanner;
use super::local_echo::LocalEchoPredictor;
use super::pty::{PtyClient, ShellAccess, SpawnedShell, spawn_shell};
use super::registry::TerminalSlot;
use super::session_title::{
    Ps1HintTracker, format_pending_command_for_shell, format_terminal_title_for_device,
    resolve_tab_own_hostname,
};
use super::{TerminalDock, TerminalStatus, is_terminal_visible_in_ui};
use crate::state::{PendingTerminalCommand, TerminalCommandFollowUp};
use crate::ui::{copy_and_toast, toast};

const PAUSE_FOR_DRAWING: Duration = Duration::from_millis(4);
const SHELL_READY_PAUSE: Duration = Duration::from_millis(350);

pub(super) struct TerminalTab {
    pub(super) host_id: HostId,
    pub(super) os_kind: RemoteOsKind,
    pub(super) shell_path: String,
    default_label: String,
    own_hostname: Option<String>,
    pub(super) host_display_name: String,
    shell_title: Option<String>,
    pub(super) custom_title: Option<String>,
    pub(super) cwd: Option<RemotePath>,
    is_scratch: bool,
    osc7: RemoteOsc7Scanner,
    pub(super) pty: Option<PtyClient>,
    pub(super) term: Term<TerminalEventListener>,
    listener: TerminalEventListener,
    parser: Processor,
    pub(super) local_echo: LocalEchoPredictor,
    pub(super) ended: bool,
    pub(super) bell_active: bool,
    pub(super) follow_up: Option<TerminalCommandFollowUp>,
    ps1_hint: Ps1HintTracker,
    _reader: Task<()>,
}

impl TerminalTab {
    pub(super) fn display_label(&self) -> String {
        let named = |name: &Option<String>| name.clone().filter(|name| !name.is_empty());
        let folder = || {
            self.cwd
                .as_ref()
                .map(|path| path.basename(self.os_kind))
                .filter(|name| !name.is_empty())
        };
        named(&self.custom_title)
            .or_else(|| self.is_scratch.then(|| "Scratch".to_owned()))
            .or_else(|| {
                named(&self.shell_title).map(|title| {
                    format_terminal_title_for_device(
                        &title,
                        self.own_hostname.as_deref(),
                        &self.host_display_name,
                    )
                })
            })
            .or_else(|| folder().map(ToOwned::to_owned))
            .unwrap_or_else(|| self.default_label.clone())
    }

    pub(super) fn tab_tooltip(&self) -> Option<String> {
        let folder = self.cwd.as_ref().filter(|_| self.is_scratch)?;
        Some(folder.as_str().to_owned())
    }

    pub(super) fn size(&self) -> GridSize {
        GridSize {
            cols: self.term.columns() as u16,
            rows: self.term.screen_lines() as u16,
        }
    }

    pub(super) fn estimated_scrollback_bytes(&self) -> u64 {
        let cols = self.term.columns().max(1);
        let rows = self.term.grid().total_lines();
        (rows.saturating_mul(cols).saturating_mul(24)) as u64
    }

    fn header(&self) -> (String, bool, bool) {
        (self.display_label(), self.bell_active, self.ended)
    }

    fn take_output(&mut self, bytes: &[u8]) -> (Option<String>, Option<String>) {
        if let Some(cwd) = self.osc7.push(bytes, self.os_kind) {
            self.cwd = Some(cwd);
        }
        let ps1_hint = self.ps1_hint.push(bytes);
        self.parser.advance(&mut self.term, bytes);
        self.drop_cleared_rows();
        let mut copied = None;
        for event in self.listener.drain_events() {
            match event {
                TerminalUiEvent::PtyWrite(reply) => {
                    if let Some(pty) = self.pty.as_ref() {
                        pty.write_bytes(reply.into_bytes());
                    }
                }
                TerminalUiEvent::Title(title) => self.shell_title = title,
                TerminalUiEvent::Bell => self.bell_active = true,
                TerminalUiEvent::ClipboardStore(text) => copied = Some(text),
            }
        }
        (copied, ps1_hint)
    }
}

impl TerminalDock {
    pub(super) fn spawn_session(
        &mut self,
        queued_command: Option<String>,
        focus_after: bool,
        cx: &mut Context<Self>,
    ) {
        let _ = self.spawn_shell(None, queued_command, None, focus_after, cx);
    }

    pub(super) fn spawn_pending_session(
        &mut self,
        pending: PendingTerminalCommand,
        focus_after: bool,
        cx: &mut Context<Self>,
    ) {
        if let Some(tab_id) =
            self.spawn_shell(None, Some(pending.command.clone()), None, focus_after, cx)
        {
            self.pending_tab_commands.insert(tab_id, pending);
        }
    }

    pub(crate) fn open_in_folder(&mut self, folder: ResourceRef, cx: &mut Context<Self>) {
        self.active_panel_tab = super::BottomPanelTab::Terminal;
        self.output_feed = None;
        let _ = self.spawn_shell(None, None, Some(folder), true, cx);
        self.state
            .update(cx, |state, cx| state.open_terminal_surface(cx));
        self.sync_problems_active(cx);
    }

    pub(super) fn spawn_shell(
        &mut self,
        chosen_shell: Option<String>,
        queued_command: Option<String>,
        folder: Option<ResourceRef>,
        focus_after: bool,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        cx.notify();
        let Ok(scope) = self.project_authority.current_scope() else {
            let message = "Invalid active project identifier.".to_owned();
            self.status = Some(TerminalStatus::Error(message));
            return None;
        };
        let host_id = self.active_host_id();
        let is_idle = queued_command.is_none();
        let tab_id = self
            .registry
            .begin_spawn_for_host(host_id, &scope, queued_command);
        let state = self.state.read(cx);
        let os_kind = state.active_host_os();
        let shell = chosen_shell.or_else(|| match state.editor_settings.get("terminal.shell")? {
            EditorValue::Text(shell) => Some((*shell).to_owned()),
            _ => None,
        });
        let access = ShellAccess {
            runtime: state.runtime.clone(),
            projects: self.project_authority.clone(),
            scope,
            folder,
        };
        if is_idle && state.window_mode == sage_domain::chat::WorkbenchWindowMode::Editor {
            self.note_editor_spawn(tab_id);
        }
        self.status = Some(TerminalStatus::Starting);
        self.pending_focus |= focus_after;

        let scope = access.scope.clone();
        let size = self.viewport_size;
        let spawned = spawn_shell(access, host_id, os_kind, size, shell);
        cx.spawn(async move |dock, cx| {
            let spawned = spawned.await;
            dock.update(cx, |dock, cx| {
                cx.notify();
                let problem = match spawned {
                    Ok(Ok(shell)) => {
                        let authority = &dock.project_authority;
                        let slot = dock.registry.complete_spawn_for_host(
                            shell.host_id,
                            tab_id,
                            &scope,
                            authority,
                        );
                        if let Some(slot) = slot {
                            dock.attach_shell(slot, shell, size, cx);
                        } else {
                            dock.sleepable_tabs.remove(&tab_id);
                            dock.pending_tab_commands.remove(&tab_id);
                        }
                        return;
                    }
                    Ok(Err(error)) => format!("Could not start terminal: {error}"),
                    Err(_) => "Terminal launch cancelled.".to_owned(),
                };
                dock.sleepable_tabs.remove(&tab_id);
                dock.pending_tab_commands.remove(&tab_id);
                dock.registry.close_tab(tab_id);
                dock.status = Some(TerminalStatus::Error(problem));
            })
            .ok();
        })
        .detach();
        Some(tab_id)
    }

    fn attach_shell(
        &mut self,
        slot: TerminalSlot,
        shell: SpawnedShell,
        spawned_size: GridSize,
        cx: &mut Context<Self>,
    ) {
        let (tab_id, project_id) = (slot.tab_id, &slot.project_id);
        if slot.host_id == self.active_host_id() && *project_id == self.active_project_key() {
            self.status = None;
        }
        let state = self.state.read(cx);
        let size = self.viewport_size;
        let listener =
            TerminalEventListener::new(state.palette().is_dark, self.window_size_of(size));
        let config = TermConfig {
            scrolling_history: SCROLLBACK_HISTORY,
            ..TermConfig::default()
        };
        if size != spawned_size {
            shell.pty.resize(size);
        }
        let mut output = shell.pty.read_output();
        let reader = cx.spawn(async move |dock, cx| {
            while let Some(bytes) = output.recv().await {
                let shown = dock.update(cx, |dock, cx| dock.take_output(tab_id, &bytes, cx));
                if shown.is_err() {
                    return;
                }
                if bytes.len() == OUTPUT_PAGE_BYTES {
                    cx.background_executor().timer(PAUSE_FOR_DRAWING).await;
                }
            }
            dock.update(cx, |dock, cx| {
                dock.registry.mark_ended(tab_id);
                let follow_up = dock.sessions.get_mut(&tab_id).and_then(|tab| {
                    tab.ended = true;
                    tab.local_echo.reset();
                    // Release exited PTY handle and worker tasks immediately while keeping
                    // read-only scrollback visible until tab close (#1438).
                    tab.pty = None;
                    tab.follow_up.take()
                });
                if let Some(follow_up) = follow_up {
                    dock.state.update(cx, |state, cx| {
                        state.finish_harness_terminal_command(follow_up, cx);
                    });
                }
                cx.notify();
            })
            .ok();
        });
        let own_hostname = resolve_tab_own_hostname(state, shell.host_id);
        let host_display_name = state.host_display_name(&shell.host_id);
        let is_scratch =
            project_id == HOME_TERMINAL_PROJECT_ID || state.is_project_private(project_id);
        let pending_cmd = self.pending_tab_commands.remove(&tab_id);
        let queued_to_run = match pending_cmd.as_ref() {
            Some(pending) => Some(format_pending_command_for_shell(
                pending,
                Some(&shell.shell_path),
                shell.os_kind == RemoteOsKind::Windows,
            )),
            None => slot.queued_command,
        };
        let typed = slot.typed.unwrap_or_default();
        if !typed.is_empty() || queued_to_run.is_some() {
            self.mark_tab_used(tab_id);
        }
        let echo_reset = shell.pty.echo_reset_flag();
        let tab = TerminalTab {
            host_id: shell.host_id,
            os_kind: shell.os_kind,
            default_label: friendly_shell_name(&shell.shell_path),
            shell_path: shell.shell_path,
            own_hostname: own_hostname.clone(),
            host_display_name,
            shell_title: None,
            custom_title: None,
            cwd: shell.folder,
            is_scratch,
            osc7: RemoteOsc7Scanner::for_host(own_hostname),
            pty: Some(shell.pty),
            term: Term::new(config, &size, listener.clone()),
            listener,
            parser: Processor::new(),
            local_echo: LocalEchoPredictor::new(!shell.host_id.is_local(), echo_reset),
            ended: false,
            bell_active: false,
            follow_up: pending_cmd.and_then(|p| p.follow_up),
            ps1_hint: Ps1HintTracker::default(),
            _reader: reader,
        };
        if let Some(pty) = tab.pty.as_ref() {
            pty.write_bytes(typed);
        }
        self.sessions.insert(tab_id, tab);
        if let Some(command) = queued_to_run {
            cx.spawn(async move |dock, cx| {
                cx.background_executor().timer(SHELL_READY_PAUSE).await;
                dock.update(cx, |dock, _| {
                    if let Some(tab) = dock.sessions.get(&tab_id).filter(|tab| !tab.ended)
                        && let Some(pty) = tab.pty.as_ref()
                    {
                        pty.write_bytes(format!("{command}\r").into_bytes());
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    fn take_output(&mut self, tab_id: usize, bytes: &[u8], cx: &mut Context<Self>) {
        let is_active = self.active_tab_id() == Some(tab_id);
        let is_visible = is_terminal_visible_in_ui(self.state.read(cx));
        let Some(tab) = self.sessions.get_mut(&tab_id) else {
            return;
        };
        let header = tab.header();
        let (copied, ps1_hint) = tab.take_output(bytes);
        let is_header_changed = header != tab.header();
        let (is_focused, last, now) =
            (self.terminal_focused, self.last_osc52_write, Instant::now());
        self.reconcile_local_echo_output(tab_id, bytes, now, cx);
        if let Some(text) = copied
            && admit_osc52_clipboard_write(is_visible, is_focused, is_active, last, now)
        {
            self.last_osc52_write = Some(now);
            copy_and_toast(&self.state, text, "Terminal copied to clipboard", cx);
        }
        if let Some(hint) = ps1_hint {
            toast(&self.state, hint, false, cx);
        }
        if is_active && is_visible {
            self.schedule_find_refresh(cx);
        }
        if is_visible || is_header_changed {
            cx.notify();
        }
    }

    pub(super) fn apply_viewport_resize(&mut self, size: GridSize, cx: &mut Context<Self>) {
        self.viewport_size = size;
        if let Some(tab) = self.active_tab_mut()
            && tab.size() != size
        {
            tab.term.resize(size);
            tab.local_echo.reset();
            if let Some(pty) = tab.pty.as_ref() {
                pty.resize(size);
            }
            self.tell_programs(cx);
            cx.notify();
        }
    }

    pub(super) fn tell_programs(&self, cx: &Context<Self>) {
        let is_dark = self.state.read(cx).palette().is_dark;
        for tab in self.sessions.values() {
            let size = self.window_size_of(tab.size());
            tab.listener.update(is_dark, size);
        }
    }

    fn window_size_of(&self, size: GridSize) -> WindowSize {
        let cell = self.viewport_geom.get().cell;
        WindowSize {
            num_lines: size.rows,
            num_cols: size.cols,
            cell_width: cell.width.round().max(1.0) as u16,
            cell_height: cell.height.round().max(1.0) as u16,
        }
    }
}
