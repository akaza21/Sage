//! Terminal tab session lifecycle: PTY spawning, output reader attachment, resize, and close.

use std::path::PathBuf;
use std::time::Instant;

use alacritty_terminal::Term;
use alacritty_terminal::term::Config as TermConfig;
use alacritty_terminal::vte::ansi::Processor;
use gpui::{Context, Task};
use sage_domain::resource::ResourceRef;
use sage_workbench_store::EditorValue;

use super::ansi::{SCROLLBACK_HISTORY, TermDimensions};
use super::events::{
    Osc7Scanner, TerminalEventListener, TerminalUiEvent, admit_osc52_clipboard_write,
    friendly_shell_name,
};
use super::header_menu::HeaderMenu;
use super::is_terminal_visible_in_ui;
use super::pty::{
    PtyChunk, PtyClient, SpawnedSession, spawn_output_reader, spawn_pty, terminate_spawned_session,
};
use super::registry::{CompleteSpawnOutcome, TerminalCapacityError};
use super::{TerminalDock, TerminalStatus};
use crate::ui::copy_and_toast;
use crate::ui::toast;

pub(super) struct TerminalTab {
    pub(super) default_label: String,
    pub(super) shell_title: Option<String>,
    pub(super) custom_title: Option<String>,
    pub(super) cwd: Option<PathBuf>,
    pub(super) is_scratch: bool,
    pub(super) osc7: Osc7Scanner,
    pub(super) pty: PtyClient,
    pub(super) term: Term<TerminalEventListener>,
    pub(super) listener: TerminalEventListener,
    pub(super) parser: Processor,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) ended: bool,
    pub(super) bell_active: bool,
    pub(super) cleared_rows: usize,
    _reader_task: Task<()>,
}

impl TerminalTab {
    pub(super) fn display_label(&self) -> String {
        if let Some(custom) = self.custom_title.as_deref().filter(|s| !s.is_empty()) {
            return custom.to_owned();
        }
        if self.is_scratch {
            return "Scratch".to_owned();
        }
        if let Some(title) = self.shell_title.as_deref().filter(|s| !s.is_empty()) {
            return title.to_owned();
        }
        if let Some(folder) = self
            .cwd
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
        {
            return folder.to_owned();
        }
        self.default_label.clone()
    }

    pub(super) fn tab_tooltip(&self) -> Option<String> {
        self.is_scratch
            .then(|| self.cwd.as_deref().map(|p| p.display().to_string()))
            .flatten()
    }
}

impl TerminalDock {
    pub(super) fn spawn_session(
        &mut self,
        queued_command: Option<String>,
        focus_after: bool,
        cx: &mut Context<Self>,
    ) {
        self.spawn_shell(None, queued_command, None, focus_after, cx);
    }

    pub(crate) fn open_in_folder(&mut self, folder: ResourceRef, cx: &mut Context<Self>) {
        self.output_feed = None;
        self.spawn_shell(None, None, Some(folder), true, cx);
        self.state
            .update(cx, |state, cx| state.open_terminal_surface(cx));
    }

    pub(super) fn spawn_shell(
        &mut self,
        chosen_shell: Option<String>,
        queued_command: Option<String>,
        folder: Option<ResourceRef>,
        focus_after: bool,
        cx: &mut Context<Self>,
    ) {
        let Ok(scope) = self.project_authority.current_scope() else {
            self.status = Some(TerminalStatus::Error(
                "Invalid active project identifier.".into(),
            ));
            cx.notify();
            return;
        };
        let active_key = scope.project.as_str().to_owned();
        if self.registry.can_spawn_for(&active_key) == Err(TerminalCapacityError::GlobalLimit) {
            self.reap_oldest_exited_background_session(&active_key);
        }
        let idle = queued_command.is_none();
        let pending = match self.registry.begin_spawn(&scope, queued_command) {
            Ok(pending) => pending,
            Err(cap) => {
                if cap == TerminalCapacityError::GlobalLimit
                    && !self.registry.other_project_tabs(&active_key).is_empty()
                {
                    self.header_menu = Some(HeaderMenu::OtherProjects);
                }
                let msg = cap.message().to_owned();
                self.status = Some(TerminalStatus::Error(msg.clone()));
                toast(&self.state, msg, false, cx);
                cx.notify();
                return;
            }
        };
        let tab_id = pending.tab_id;
        let (runtime, shell_override, mode) = {
            let snap = self.state.read(cx);
            let shell = snap
                .editor_settings
                .get("terminal.shell")
                .and_then(|v| match v {
                    EditorValue::Text(s) => Some((*s).to_owned()),
                    _ => None,
                });
            let shell = chosen_shell.or(shell);
            (snap.runtime.clone(), shell, snap.window_mode)
        };
        if idle && mode == sage_domain::chat::WorkbenchWindowMode::Editor {
            self.note_editor_spawn(tab_id);
        }
        self.status = Some(TerminalStatus::Starting);
        self.pending_focus |= focus_after;
        cx.notify();

        let authority = self.project_authority.clone();
        let mut rx = spawn_pty(
            runtime.clone(),
            authority,
            scope,
            self.viewport_cols,
            self.viewport_rows,
            shell_override,
            folder,
        );
        cx.spawn(async move |weak, cx| {
            let result = rx.recv().await;
            let _ = weak.update(cx, |this, cx| {
                match result {
                    Some(Ok(spawned)) => {
                        let typed = this.registry.take_typed(tab_id);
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
                                    this.status = None;
                                }
                                this.attach_session(
                                    tab_id,
                                    &project_id,
                                    spawned,
                                    queued_command,
                                    cx,
                                );
                                if let Some((tab, typed)) = this.sessions.get(&tab_id).zip(typed) {
                                    let _ = tab.pty.write_bytes(typed);
                                }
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
                        this.status = Some(TerminalStatus::Error(format!(
                            "Failed to start terminal: {err}"
                        )));
                    }
                    None => {
                        this.registry.fail_spawn(tab_id);
                        this.status =
                            Some(TerminalStatus::Error("Terminal launch cancelled.".into()));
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
        let geom = self.viewport_geom.get();
        let cell_w = geom.cell_width.round().max(1.0) as u16;
        let cell_h = geom.line_height.round().max(1.0) as u16;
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
                        let is_active =
                            this.registry.active_tab_id(&this.active_project_key()) == Some(tab_id);
                        let is_visible = is_terminal_visible_in_ui(this.state.read(cx));
                        let mut pending_clipboard: Option<String> = None;
                        let mut got_bytes = false;
                        let header_dirty;
                        {
                            let Some(tab) = this.sessions.get_mut(&tab_id) else {
                                return false;
                            };
                            let header = (tab.display_label(), tab.bell_active, tab.ended);
                            match chunk {
                                PtyChunk::Bytes(bytes) => {
                                    got_bytes = true;
                                    if let Some(cwd) = tab.osc7.push(&bytes) {
                                        tab.cwd = Some(cwd);
                                    }
                                    tab.parser.advance(&mut tab.term, &bytes);
                                    tab.drop_cleared_rows();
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
                                                pending_clipboard = Some(text);
                                            }
                                        }
                                    }
                                }
                                PtyChunk::Ended => {
                                    tab.ended = true;
                                    this.registry.mark_ended(tab_id);
                                }
                            }
                            header_dirty =
                                header != (tab.display_label(), tab.bell_active, tab.ended);
                        }
                        if let Some(text) = pending_clipboard {
                            let now = Instant::now();
                            if admit_osc52_clipboard_write(
                                is_visible,
                                this.terminal_focused,
                                is_active,
                                this.last_osc52_write,
                                now,
                            ) {
                                this.last_osc52_write = Some(now);
                                copy_and_toast(
                                    &this.state,
                                    text,
                                    "Terminal copied to clipboard",
                                    cx,
                                );
                            }
                        }
                        if got_bytes && is_active && this.find_open {
                            this.schedule_find_refresh(cx);
                        }
                        if is_visible || header_dirty {
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        });

        let is_scratch = project_id == super::authority::HOME_TERMINAL_PROJECT_ID
            || self.state.read(cx).is_project_private(project_id);
        self.sessions.insert(
            tab_id,
            TerminalTab {
                default_label: friendly_shell_name(&spawned.shell_name),
                shell_title: None,
                custom_title: None,
                cwd: spawned.initial_cwd,
                is_scratch,
                osc7: Osc7Scanner::default(),
                pty,
                term,
                listener,
                parser: Processor::new(),
                cols,
                rows,
                ended: false,
                bell_active: false,
                cleared_rows: 0,
                _reader_task: reader_task,
            },
        );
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

    /// Resizes ONLY the currently visible active tab so hidden tabs keep their own size (`A9` / N9).
    pub(super) fn apply_viewport_resize(&mut self, rows: u16, cols: u16, cx: &mut Context<Self>) {
        self.viewport_cols = cols;
        self.viewport_rows = rows;
        let is_dark = self.state.read(cx).palette().is_dark;
        let geom = self.viewport_geom.get();
        let cell_w = geom.cell_width.round().max(1.0) as u16;
        let cell_h = geom.line_height.round().max(1.0) as u16;
        let dims = TermDimensions {
            cols: usize::from(cols),
            rows: usize::from(rows),
        };
        if let Some(tab) = self.active_tab_mut() {
            let resized = tab.cols != cols || tab.rows != rows;
            if resized {
                tab.term.resize(dims);
                tab.pty.resize(rows, cols);
                tab.cols = cols;
                tab.rows = rows;
            }
            tab.listener
                .update_theme_and_metrics(is_dark, tab.cols, tab.rows, cell_w, cell_h);
            if resized {
                cx.notify();
            }
        }
    }

    pub(super) fn sync_listener_metrics(&self, is_dark: bool, cell_width: f32, line_height: f32) {
        let cell_w = cell_width.round().max(1.0) as u16;
        let cell_h = line_height.round().max(1.0) as u16;
        for tab in self.sessions.values() {
            tab.listener
                .update_theme_and_metrics(is_dark, tab.cols, tab.rows, cell_w, cell_h);
        }
    }
}
