//! Direct-VT GPU-native integrated terminal dock.
//!
//! Sends real VT100/xterm keystrokes straight into `sage_terminal::TerminalSessionPort`
//! (`ConPTY`/Unix PTY) and renders the `alacritty_terminal` grid directly on the GPU.

mod ansi;
pub mod authority;
mod header;
mod pty;
pub mod registry;
mod render;
mod session;
pub mod vt_keys;

use std::collections::HashMap;

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use gpui::{
    ClipboardItem, Context, Entity, FocusHandle, IntoElement, KeyDownEvent, Keystroke, Render,
    ScrollDelta, ScrollEvent, Subscription, Window,
};

use crate::state::WorkbenchState;

use self::ansi::extract_visible_text;
pub use self::authority::{HOME_TERMINAL_PROJECT_ID, TerminalProjectAuthority};
pub use self::registry::{
    CAPACITY_IDLE_EVICT_MS, CompleteSpawnOutcome, IDLE_BACKGROUND_REAP_MS, LiveTabSlot,
    MAX_TERMINAL_TABS, MAX_TERMINALS_PER_PROJECT, PendingSpawn, TerminalCapacityError,
    TerminalTabRegistry,
};
use self::session::TerminalTab;
use self::vt_keys::{
    encode_keystroke_with_mode, is_copy_shortcut, is_paste_shortcut, is_toggle_dock_shortcut,
    should_intercept_before_workbench, wrap_bracketed_paste,
};

const DEFAULT_COLS: u16 = 120;
const DEFAULT_ROWS: u16 = 12;

pub struct TerminalDock {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) focus_handle: FocusHandle,
    pub(super) project_authority: TerminalProjectAuthority,
    pub(super) registry: TerminalTabRegistry,
    sessions: HashMap<usize, TerminalTab>,
    pub(super) known_project_roots: HashMap<String, Vec<String>>,
    pub(super) status_note: Option<String>,
    pub(super) viewport_cols: u16,
    pub(super) viewport_rows: u16,
    pub(super) pending_focus: bool,
    pub(super) other_projects_menu_open: bool,
    was_open: bool,
    _subscriptions: Vec<Subscription>,
}

impl TerminalDock {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let weak = cx.weak_entity();
        let interceptor_focus = focus_handle.clone();
        let key_sub = cx.intercept_keystrokes(move |event, window, cx| {
            if !interceptor_focus.is_focused(window)
                || !should_intercept_before_workbench(&event.keystroke)
            {
                return;
            }
            let handled = weak
                .update(cx, |this, cx| this.handle_keystroke(&event.keystroke, cx))
                .unwrap_or(false);
            if handled {
                cx.stop_propagation();
            }
        });
        let focus_sub = cx.on_focus(&focus_handle, window, |_, _, cx| cx.notify());
        let blur_sub = cx.on_blur(&focus_handle, window, |_, _, cx| cx.notify());
        let state_sub = cx.observe(&state, |this, state, cx| {
            let (terminal_open, has_pending_cmd, active_pid, active_roots, live_ids, runtime) = {
                let snap = state.read(cx);
                let active_proj = snap.active_project.as_ref().filter(|p| !p.roots.is_empty());
                let pid = active_proj.map(|p| p.id.clone());
                let roots =
                    active_proj.map(|p| p.roots.iter().map(|r| r.id.clone()).collect::<Vec<_>>());
                let mut live: Vec<String> = snap.projects.iter().map(|p| p.id.clone()).collect();
                if let Some(ref p) = pid {
                    live.push(p.clone());
                }
                (
                    snap.terminal_open,
                    snap.pending_terminal_command.is_some(),
                    pid,
                    roots,
                    live,
                    snap.runtime.clone(),
                )
            };
            if this
                .project_authority
                .sync_project(active_pid.as_deref())
                .is_some()
            {
                // Switching projects changes only the visible tab filter; other
                // projects' running terminals stay alive in the background.
                this.status_note = None;
                this.other_projects_menu_open = false;
                let active_key = this.active_project_key();
                let now_ms = sage_core::time::now_millis().max(0) as u64;
                this.registry.touch_project(&active_key, now_ms);
                this.reap_idle_background_sessions(&active_key, now_ms);
            }
            if let (Some(pid), Some(roots)) = (active_pid.as_deref(), active_roots) {
                let roots_changed = this
                    .known_project_roots
                    .get(pid)
                    .is_some_and(|prev| prev != &roots);
                if roots_changed {
                    let _ = this.project_authority.reload_project(pid);
                    this.reap_project_sessions(pid, &runtime);
                }
                this.known_project_roots.insert(pid.to_owned(), roots);
            }
            for removed_pid in this.project_authority.reconcile_live_projects(&live_ids) {
                this.reap_project_sessions(removed_pid.as_str(), &runtime);
            }
            if has_pending_cmd {
                let taken = state.update(cx, |s, _| s.pending_terminal_command.take());
                if let Some(pending) = taken {
                    this.run_command(pending.command, cx);
                }
            }
            if terminal_open && !this.was_open {
                this.pending_focus = true;
            }
            this.was_open = terminal_open;
            if terminal_open {
                let active_key = this.active_project_key();
                let now_ms = sage_core::time::now_millis().max(0) as u64;
                this.reap_idle_background_sessions(&active_key, now_ms);
                if this.registry.project_count(&active_key) == 0 {
                    if matches!(
                        this.registry.can_spawn_for(&active_key),
                        Err(TerminalCapacityError::GlobalLimit)
                    ) {
                        this.evict_one_idle_background_session(&active_key, now_ms);
                    }
                    match this.registry.can_spawn_for(&active_key) {
                        Ok(()) => this.spawn_session(None, cx),
                        Err(cap) => this.status_note = Some(cap.message().to_owned()),
                    }
                }
            }
            cx.notify();
        });

        let (was_open, initial_pid, initial_roots) = {
            let snap = state.read(cx);
            let active_proj = snap.active_project.as_ref().filter(|p| !p.roots.is_empty());
            let pid = active_proj.map(|p| p.id.clone());
            let roots = active_proj.map(|p| {
                (
                    p.id.clone(),
                    p.roots.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
                )
            });
            (snap.terminal_open, pid, roots)
        };
        let mut known_project_roots = HashMap::new();
        if let Some((pid, roots)) = initial_roots {
            known_project_roots.insert(pid, roots);
        }
        Self {
            state,
            focus_handle,
            project_authority: TerminalProjectAuthority::new(initial_pid.as_deref()),
            registry: TerminalTabRegistry::new(),
            sessions: HashMap::new(),
            known_project_roots,
            status_note: None,
            viewport_cols: DEFAULT_COLS,
            viewport_rows: DEFAULT_ROWS,
            pending_focus: was_open,
            other_projects_menu_open: false,
            was_open,
            _subscriptions: vec![key_sub, focus_sub, blur_sub, state_sub],
        }
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    pub(crate) fn has_focus(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    pub(crate) fn is_focus_handle(&self, handle: &FocusHandle) -> bool {
        self.focus_handle == *handle
    }

    pub(super) fn active_project_key(&self) -> String {
        self.project_authority.active_project_key()
    }

    fn active_tab(&self) -> Option<&TerminalTab> {
        let project_key = self.active_project_key();
        let id = self.registry.active_tab_id(&project_key)?;
        self.sessions.get(&id)
    }

    fn active_tab_mut(&mut self) -> Option<&mut TerminalTab> {
        let project_key = self.active_project_key();
        let id = self.registry.active_tab_id(&project_key)?;
        self.sessions.get_mut(&id)
    }

    pub(super) fn active_is_pending(&self) -> bool {
        let project_key = self.active_project_key();
        self.registry
            .active_tab_id(&project_key)
            .is_some_and(|id| self.registry.is_pending(id))
    }

    pub(super) fn select_tab(
        &mut self,
        tab_id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_key = self.active_project_key();
        if self.registry.select_tab(&project_key, tab_id) {
            let now_ms = sage_core::time::now_millis().max(0) as u64;
            self.registry.record_activity(tab_id, now_ms);
            self.other_projects_menu_open = false;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub(super) fn clear_active(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            tab.parser.advance(&mut tab.term, b"\x1b[2J\x1b[3J\x1b[H");
            tab.term.scroll_display(Scroll::Bottom);
            cx.notify();
        }
    }

    pub(super) fn copy_visible_output(&self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab() {
            let text = extract_visible_text(&tab.term);
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        }
    }

    pub(super) fn paste_clipboard(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx
            .read_from_clipboard()
            .and_then(|item| item.text())
            .filter(|t| !t.is_empty())
        else {
            return;
        };
        let wrote = {
            let Some(tab) = self.active_tab_mut() else {
                return;
            };
            let bracketed = tab.term.mode().contains(TermMode::BRACKETED_PASTE);
            let payload = wrap_bracketed_paste(&text, bracketed);
            if tab.term.grid().display_offset() > 0 {
                tab.term.scroll_display(Scroll::Bottom);
                cx.notify();
            }
            tab.pty.write_bytes(payload)
        };
        if let Some(id) = self.registry.active_tab_id(&self.active_project_key()) {
            let now_ms = sage_core::time::now_millis().max(0) as u64;
            self.registry.record_activity(id, now_ms);
        }
        if !wrote {
            self.notify_input_buffer_full(cx);
        }
    }

    fn notify_input_buffer_full(&self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.push_toast("Terminal input buffer full", true);
            cx.notify();
        });
    }

    pub(super) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.handle_keystroke(&event.keystroke, cx) {
            cx.stop_propagation();
        }
    }

    fn handle_keystroke(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) -> bool {
        if !self.state.read(cx).terminal_open || is_toggle_dock_shortcut(keystroke) {
            return false;
        }
        if is_copy_shortcut(keystroke) {
            self.copy_visible_output(cx);
            return true;
        }
        if is_paste_shortcut(keystroke) {
            self.paste_clipboard(cx);
            return true;
        }

        let wrote = {
            let Some(tab) = self.active_tab_mut() else {
                return false;
            };
            let mods = keystroke.modifiers;
            if mods.shift
                && !mods.control
                && !mods.alt
                && !mods.platform
                && !tab.term.mode().contains(TermMode::ALT_SCREEN)
                && let Some(scroll) = match keystroke.key.as_str() {
                    "pageup" => Some(Scroll::PageUp),
                    "pagedown" => Some(Scroll::PageDown),
                    _ => None,
                }
            {
                tab.term.scroll_display(scroll);
                cx.notify();
                return true;
            }

            let app_cursor = tab.term.mode().contains(TermMode::APP_CURSOR);
            let Some(bytes) = encode_keystroke_with_mode(keystroke, app_cursor) else {
                return false;
            };
            if tab.term.grid().display_offset() > 0 {
                tab.term.scroll_display(Scroll::Bottom);
                cx.notify();
            }
            tab.pty.write_bytes(bytes)
        };
        if let Some(id) = self.registry.active_tab_id(&self.active_project_key()) {
            let now_ms = sage_core::time::now_millis().max(0) as u64;
            self.registry.record_activity(id, now_ms);
        }
        if !wrote {
            self.notify_input_buffer_full(cx);
        }
        true
    }

    pub(super) fn on_scroll(
        &mut self,
        event: &ScrollEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delta = match event.delta {
            ScrollDelta::Lines(pt) => pt.y.round() as i32,
            ScrollDelta::Pixels(pt) => {
                (f32::from(pt.y) / render::TERMINAL_LINE_HEIGHT).round() as i32
            }
        };
        if delta != 0
            && let Some(tab) = self.active_tab_mut()
        {
            tab.term.scroll_display(Scroll::Delta(delta));
            cx.notify();
        }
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
        if let Some(tab) = self.active_tab_mut().filter(|t| !t.ended) {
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
        self.spawn_session(Some(trimmed.to_owned()), cx);
    }
}

impl Render for TerminalDock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_focus {
            self.pending_focus = false;
            if self.state.read(cx).overlay.is_none() {
                let handle = self.focus_handle.clone();
                window.defer(cx, move |window, cx| window.focus(&handle, cx));
            }
        }
        render::render_dock(self, window, cx)
    }
}
