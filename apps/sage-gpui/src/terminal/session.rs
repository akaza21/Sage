//! Terminal tab session lifecycle: PTY spawning, output reader attachment, resize, and close.

use alacritty_terminal::Term;
use alacritty_terminal::term::Config as TermConfig;
use alacritty_terminal::vte::ansi::Processor;
use gpui::{ClipboardItem, Context, Task};
use sage_acp_protocol::contract::SageProjectId;
use sage_domain::chat::WorkbenchWindowMode;
use sage_workbench_store::EditorValue;

use crate::runtime::BackendRuntime;
use crate::state::RightPaneLens;

use super::TerminalDock;
use super::ansi::{SCROLLBACK_HISTORY, TermDimensions};
use super::events::{TerminalEventListener, TerminalUiEvent};
use super::pty::{
    PtyChunk, PtyClient, SpawnedSession, spawn_output_reader, spawn_pty, terminate_spawned_session,
};
use super::registry::{CompleteSpawnOutcome, TerminalCapacityError};
use super::render::TERMINAL_LINE_HEIGHT;

pub(super) struct TerminalTab {
    pub(super) default_label: String,
    pub(super) shell_title: Option<String>,
    pub(super) custom_title: Option<String>,
    pub(super) pty: PtyClient,
    pub(super) term: Term<TerminalEventListener>,
    pub(super) listener: TerminalEventListener,
    pub(super) parser: Processor,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) ended: bool,
    pub(super) bell_active: bool,
    _reader_task: Task<()>,
}

impl TerminalTab {
    pub(super) fn display_label(&self) -> &str {
        self.custom_title
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| self.shell_title.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or(&self.default_label)
    }
}

impl TerminalDock {
    pub(super) fn spawn_session(&mut self, queued_command: Option<String>, cx: &mut Context<Self>) {
        let Ok(scope) = self.project_authority.current_scope() else {
            self.status_note = Some("Invalid active project identifier.".into());
            cx.notify();
            return;
        };
        let active_key = scope.project.as_str().to_owned();
        if self.registry.can_spawn_for(&active_key) == Err(TerminalCapacityError::GlobalLimit) {
            self.reap_oldest_exited_background_session(&active_key);
        }
        let pending = match self.registry.begin_spawn(&scope, queued_command) {
            Ok(pending) => pending,
            Err(cap) => {
                if cap == TerminalCapacityError::GlobalLimit
                    && !self.registry.other_project_tabs(&active_key).is_empty()
                {
                    self.other_projects_menu_open = true;
                }
                let msg = cap.message().to_owned();
                self.status_note = Some(msg.clone());
                self.state.update(cx, |state, cx| {
                    state.push_toast(msg, false);
                    cx.notify();
                });
                cx.notify();
                return;
            }
        };
        let tab_id = pending.tab_id;
        let (runtime, shell_override) = {
            let snap = self.state.read(cx);
            let shell = snap
                .editor_settings
                .get("terminal.shell")
                .and_then(|v| match v {
                    EditorValue::Text(s) => Some((*s).to_owned()),
                    _ => None,
                });
            (snap.runtime.clone(), shell)
        };
        self.status_note = Some("Starting shell...".into());
        cx.notify();

        let authority = self.project_authority.clone();
        let mut rx = spawn_pty(
            runtime.clone(),
            authority,
            scope,
            self.viewport_cols,
            self.viewport_rows,
            shell_override,
        );
        cx.spawn(async move |weak, cx| {
            let result = rx.recv().await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Some(Ok(spawned)) => {
                        let outcome = this.registry.complete_spawn(
                            tab_id,
                            &spawned.scope,
                            &this.project_authority,
                        );
                        match outcome {
                            CompleteSpawnOutcome::Attach {
                                tab_id,
                                project_id,
                                queued_command,
                                ..
                            } => {
                                if project_id == this.active_project_key() {
                                    this.status_note = None;
                                }
                                this.attach_session(
                                    tab_id,
                                    &project_id,
                                    spawned,
                                    queued_command,
                                    cx,
                                );
                            }
                            CompleteSpawnOutcome::Terminate => {
                                terminate_spawned_session(
                                    runtime.clone(),
                                    spawned.scope,
                                    spawned.handle,
                                );
                            }
                        }
                    }
                    Some(Err(err)) => {
                        this.registry.fail_spawn(tab_id);
                        this.status_note = Some(format!("Failed to start shell: {err}"));
                    }
                    None => {
                        this.registry.fail_spawn(tab_id);
                        this.status_note = Some("Terminal launch cancelled.".into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn attach_session(
        &mut self,
        tab_id: usize,
        project_id: &str,
        spawned: SpawnedSession,
        queued_command: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let cols = self.viewport_cols;
        let rows = self.viewport_rows;
        let is_dark = self.state.read(cx).palette().is_dark;
        let cell_w = self.viewport_geom.get().cell_width.round().max(1.0) as u16;
        let cell_h = TERMINAL_LINE_HEIGHT.round().max(1.0) as u16;
        let listener = TerminalEventListener::new(is_dark, cols, rows, cell_w, cell_h);
        let config = TermConfig {
            scrolling_history: SCROLLBACK_HISTORY,
            ..TermConfig::default()
        };
        let dims = TermDimensions {
            cols: usize::from(cols),
            rows: usize::from(rows),
        };
        let term = Term::new(config, &dims, listener.clone());

        let runtime = self.state.read(cx).runtime.clone();
        let authority = self.project_authority.clone();
        let pty = PtyClient::spawn(
            runtime.clone(),
            authority.clone(),
            spawned.scope.clone(),
            spawned.handle,
        );
        if cols != spawned.cols || rows != spawned.rows {
            pty.resize(rows, cols);
        }

        let mut rx = spawn_output_reader(runtime, authority, spawned.scope, spawned.handle);
        let reader_task = cx.spawn(async move |weak, cx| {
            while let Some(chunk) = rx.recv().await {
                let keep = weak
                    .update(cx, |this, cx| {
                        let Some(tab) = this.sessions.get_mut(&tab_id) else {
                            return false;
                        };
                        match chunk {
                            PtyChunk::Bytes(bytes) => {
                                tab.parser.advance(&mut tab.term, &bytes);
                                for ev in tab.listener.drain_events() {
                                    match ev {
                                        TerminalUiEvent::PtyWrite(reply) => {
                                            let _ = tab.pty.write_bytes(reply.into_bytes());
                                        }
                                        TerminalUiEvent::Title(title) => {
                                            tab.shell_title = Some(title);
                                        }
                                        TerminalUiEvent::ResetTitle => {
                                            tab.shell_title = None;
                                        }
                                        TerminalUiEvent::Bell => {
                                            tab.bell_active = true;
                                        }
                                        TerminalUiEvent::ClipboardStore(text) => {
                                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                                        }
                                    }
                                }
                            }
                            PtyChunk::Ended => {
                                tab.ended = true;
                                this.registry.mark_ended(tab_id);
                            }
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        });

        self.sessions.insert(
            tab_id,
            TerminalTab {
                default_label: spawned.shell_name,
                shell_title: None,
                custom_title: None,
                pty,
                term,
                listener,
                parser: Processor::new(),
                cols,
                rows,
                ended: false,
                bell_active: false,
                _reader_task: reader_task,
            },
        );
        if project_id == self.active_project_key() {
            self.pending_focus = true;
        }
        if let Some(cmd) = queued_command {
            cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(350))
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    if let Some(tab) = this.sessions.get_mut(&tab_id).filter(|t| !t.ended) {
                        let mut payload = cmd.into_bytes();
                        payload.push(b'\r');
                        let _ = tab.pty.write_bytes(payload);
                        cx.notify();
                    }
                });
            })
            .detach();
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
            self.other_projects_menu_open = false;
        }
        self.context_menu_pos = None;
        self.pending_paste = None;
        self.status_note = None;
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
        self.other_projects_menu_open = false;
        self.status_note = None;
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

    pub(super) fn apply_viewport_resize(&mut self, rows: u16, cols: u16, cx: &mut Context<Self>) {
        if self.viewport_cols == cols && self.viewport_rows == rows {
            return;
        }
        self.viewport_cols = cols;
        self.viewport_rows = rows;
        let is_dark = self.state.read(cx).palette().is_dark;
        let cell_w = self.viewport_geom.get().cell_width.round().max(1.0) as u16;
        let cell_h = TERMINAL_LINE_HEIGHT.round().max(1.0) as u16;
        let dims = TermDimensions {
            cols: usize::from(cols),
            rows: usize::from(rows),
        };
        for tab in self.sessions.values_mut() {
            tab.listener
                .update_theme_and_metrics(is_dark, cols, rows, cell_w, cell_h);
            if tab.cols != cols || tab.rows != rows {
                tab.term.resize(dims);
                tab.pty.resize(rows, cols);
                tab.cols = cols;
                tab.rows = rows;
            }
        }
        cx.notify();
    }

    pub(super) fn sync_listener_metrics(&self, is_dark: bool, cell_width: f32) {
        let cell_w = cell_width.round().max(1.0) as u16;
        let cell_h = TERMINAL_LINE_HEIGHT.round().max(1.0) as u16;
        for tab in self.sessions.values() {
            tab.listener.update_theme_and_metrics(
                is_dark,
                self.viewport_cols,
                self.viewport_rows,
                cell_w,
                cell_h,
            );
        }
    }
}
