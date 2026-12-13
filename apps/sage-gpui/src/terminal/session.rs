//! Terminal tab session lifecycle: PTY spawning, output reader attachment, resize, and close.

use alacritty_terminal::Term;
use alacritty_terminal::event::VoidListener;
use alacritty_terminal::term::Config as TermConfig;
use alacritty_terminal::vte::ansi::Processor;
use gpui::{Context, Task};
use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId};
use sage_terminal::TerminalScope;

use super::ansi::{SCROLLBACK_HISTORY, TermDimensions};
use super::pty::{
    HOME_TERMINAL_PROJECT_ID, PtyChunk, PtyClient, SpawnedSession, spawn_output_reader, spawn_pty,
};
use super::{MAX_TERMINAL_TABS, TerminalDock};

pub(super) struct TerminalTab {
    pub(super) id: usize,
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
    pub(super) fn spawn_session(&mut self, cx: &mut Context<Self>) {
        if self.spawning || self.sessions.len() >= MAX_TERMINAL_TABS {
            return;
        }
        let (project_id_str, runtime) = {
            let snap = self.state.read(cx);
            let pid = snap
                .active_project
                .as_ref()
                .filter(|p| !p.roots.is_empty())
                .map(|p| p.id.clone())
                .unwrap_or_else(|| HOME_TERMINAL_PROJECT_ID.to_owned());
            (pid, snap.runtime.clone())
        };
        let Ok(project) = SageProjectId::parse(project_id_str) else {
            self.status_note = Some("Invalid active project identifier.".into());
            cx.notify();
            return;
        };

        let scope = TerminalScope {
            project,
            generation: ProjectGeneration::ZERO,
            chat: None,
        };
        self.spawning = true;
        self.status_note = Some("Starting shell...".into());
        cx.notify();

        let mut rx = spawn_pty(runtime, scope, self.viewport_cols, self.viewport_rows);
        cx.spawn(async move |weak, cx| {
            let result = rx.recv().await;
            let _ = weak.update(cx, |this, cx| {
                this.spawning = false;
                match result {
                    Some(Ok(spawned)) => {
                        this.status_note = None;
                        this.attach_session(spawned, cx);
                    }
                    Some(Err(err)) => {
                        this.status_note = Some(format!("Failed to start shell: {err}"));
                    }
                    None => this.status_note = Some("Terminal launch cancelled.".into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn attach_session(&mut self, spawned: SpawnedSession, cx: &mut Context<Self>) {
        let tab_id = self.next_tab_id;
        self.next_tab_id += 1;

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
        let pty = PtyClient::spawn(runtime.clone(), spawned.scope.clone(), spawned.handle);
        if cols != spawned.cols || rows != spawned.rows {
            pty.resize(rows, cols);
        }

        let mut rx = spawn_output_reader(runtime, spawned.scope, spawned.handle);
        let reader_task = cx.spawn(async move |weak, cx| {
            while let Some(chunk) = rx.recv().await {
                let keep = weak
                    .update(cx, |this, cx| {
                        let Some(tab) = this.sessions.iter_mut().find(|t| t.id == tab_id) else {
                            return false;
                        };
                        match chunk {
                            PtyChunk::Bytes(bytes) => tab.parser.advance(&mut tab.term, &bytes),
                            PtyChunk::Ended => tab.ended = true,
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

        self.sessions.push(TerminalTab {
            id: tab_id,
            label: format!("{} #{tab_id}", spawned.shell_name),
            pty,
            term,
            parser: Processor::new(),
            cols,
            rows,
            ended: false,
            _reader_task: reader_task,
        });
        self.active_tab_id = Some(tab_id);
        self.pending_focus = true;
        if let Some(cmd) = self.queued_command.take() {
            cx.spawn(async move |weak, cx| {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(350))
                    .await;
                let _ = weak.update(cx, |this, cx| {
                    if let Some(tab) = this
                        .sessions
                        .iter_mut()
                        .find(|t| t.id == tab_id && !t.ended)
                    {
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
        let Some(pos) = self.sessions.iter().position(|t| t.id == tab_id) else {
            return;
        };
        self.sessions.remove(pos).pty.close();
        if self.active_tab_id == Some(tab_id) {
            self.active_tab_id = self
                .sessions
                .get(pos.saturating_sub(1))
                .or_else(|| self.sessions.first())
                .map(|t| t.id);
        }
        cx.notify();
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
        for tab in &mut self.sessions {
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
