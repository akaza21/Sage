//! Terminal tab session lifecycle: PTY spawning, output reader attachment, resize, and close.

use alacritty_terminal::Term;
use alacritty_terminal::event::VoidListener;
use alacritty_terminal::term::Config as TermConfig;
use alacritty_terminal::vte::ansi::Processor;
use gpui::{Context, Task};
use sage_acp_protocol::contract::SageProjectId;

use crate::runtime::BackendRuntime;

use super::TerminalDock;
use super::ansi::{SCROLLBACK_HISTORY, TermDimensions};
use super::pty::{
    PtyChunk, PtyClient, SpawnedSession, spawn_output_reader, spawn_pty, terminate_spawned_session,
};
use super::registry::{CompleteSpawnOutcome, IDLE_BACKGROUND_REAP_MS, TerminalCapacityError};

pub(super) struct TerminalTab {
    pub(super) label: String,
    pub(super) pty: PtyClient,
    pub(super) term: Term<VoidListener>,
    pub(super) parser: Processor,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) ended: bool,
    _reader_task: Task<()>,
}

impl TerminalDock {
    pub(super) fn spawn_session(&mut self, queued_command: Option<String>, cx: &mut Context<Self>) {
        let Ok(scope) = self.project_authority.current_scope() else {
            self.status_note = Some("Invalid active project identifier.".into());
            cx.notify();
            return;
        };
        let active_key = scope.project.as_str().to_owned();
        let now_ms = sage_core::time::now_millis().max(0) as u64;
        self.reap_idle_background_sessions(&active_key, now_ms);
        if matches!(
            self.registry.can_spawn_for(&active_key),
            Err(TerminalCapacityError::GlobalLimit)
        ) {
            self.evict_one_idle_background_session(&active_key, now_ms);
        }
        let pending = match self.registry.begin_spawn(&scope, queued_command) {
            Ok(pending) => pending,
            Err(cap) => {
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
        let runtime = self.state.read(cx).runtime.clone();
        self.status_note = Some("Starting shell...".into());
        cx.notify();

        let authority = self.project_authority.clone();
        let mut rx = spawn_pty(
            runtime.clone(),
            authority,
            scope,
            self.viewport_cols,
            self.viewport_rows,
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
        let config = TermConfig {
            scrolling_history: SCROLLBACK_HISTORY,
            ..TermConfig::default()
        };
        let dims = TermDimensions {
            cols: usize::from(cols),
            rows: usize::from(rows),
        };
        let term = Term::new(config, &dims, VoidListener);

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
                                let now_ms = sage_core::time::now_millis().max(0) as u64;
                                this.registry.record_activity(tab_id, now_ms);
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
                label: format!("{} #{tab_id}", spawned.shell_name),
                pty,
                term,
                parser: Processor::new(),
                cols,
                rows,
                ended: false,
                _reader_task: reader_task,
            },
        );
        let now_ms = sage_core::time::now_millis().max(0) as u64;
        self.registry.record_activity(tab_id, now_ms);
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
        if self
            .registry
            .other_project_tabs(&self.active_project_key())
            .is_empty()
        {
            self.other_projects_menu_open = false;
        }
        self.status_note = None;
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

    pub(super) fn reap_idle_background_sessions(&mut self, active_key: &str, now_ms: u64) {
        for tab_id in
            self.registry
                .reap_idle_background(active_key, now_ms, IDLE_BACKGROUND_REAP_MS)
        {
            if let Some(tab) = self.sessions.remove(&tab_id) {
                tab.pty.close();
            }
        }
    }

    pub(super) fn evict_one_idle_background_session(&mut self, active_key: &str, now_ms: u64) {
        if let Some(tab_id) = self
            .registry
            .evict_background_for_capacity(active_key, now_ms)
            && let Some(tab) = self.sessions.remove(&tab_id)
        {
            tab.pty.close();
        }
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
        let dims = TermDimensions {
            cols: usize::from(cols),
            rows: usize::from(rows),
        };
        for tab in self.sessions.values_mut() {
            if tab.cols != cols || tab.rows != rows {
                tab.term.resize(dims);
                tab.pty.resize(rows, cols);
                tab.cols = cols;
                tab.rows = rows;
            }
        }
        cx.notify();
    }
}
