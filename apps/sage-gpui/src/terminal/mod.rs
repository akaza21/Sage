//! GPU-native integrated terminal hosted in the Agent right pane (`RightPaneLens::Terminal`)
//! and the Editor bottom dock (`T1`–`T5`).

mod ansi;
pub mod authority;
pub mod events;
pub mod find;
mod grid_paint;
mod header;
mod input;
pub mod links;
mod menu;
mod pty;
pub mod registry;
mod render;
pub mod selection;
mod session;
pub mod vt_keys;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use alacritty_terminal::grid::Scroll;
use gpui::{
    AppContext as _, Context, Entity, FocusHandle, IntoElement, Pixels, Point, Render, Size,
    Subscription, Window, px,
};
use gpui_component::input::{InputEvent, InputState};
use sage_domain::chat::WorkbenchWindowMode;

use crate::state::{RightPaneLens, WorkbenchState};

pub use self::authority::{HOME_TERMINAL_PROJECT_ID, TerminalProjectAuthority};
pub use self::events::{TerminalEventListener, TerminalUiEvent};
use self::find::TerminalFindMatch;
pub use self::registry::{
    CompleteSpawnOutcome, LiveTabSlot, MAX_TERMINAL_TABS, MAX_TERMINALS_PER_PROJECT, PendingSpawn,
    TerminalCapacityError, TerminalTabRegistry,
};
use self::session::TerminalTab;
use self::vt_keys::should_intercept_before_workbench;

const DEFAULT_COLS: u16 = 120;
const DEFAULT_ROWS: u16 = 16;

#[derive(Clone, Copy)]
pub(super) struct ViewportGeometry {
    pub(super) origin: Point<Pixels>,
    pub(super) size: Size<Pixels>,
    pub(super) cell_width: f32,
    pub(super) line_height: f32,
}

impl Default for ViewportGeometry {
    fn default() -> Self {
        Self {
            origin: Point::default(),
            size: Size::new(px(640.0), px(280.0)),
            cell_width: 7.5,
            line_height: 18.0,
        }
    }
}

pub(crate) fn is_terminal_visible_in_ui(state: &WorkbenchState) -> bool {
    match state.window_mode {
        WorkbenchWindowMode::Agent => {
            state.right_pane_open && state.right_pane_lens == RightPaneLens::Terminal
        }
        WorkbenchWindowMode::Editor => state.terminal_open,
    }
}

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
    pub(super) viewport_geom: Rc<Cell<ViewportGeometry>>,
    pub(super) selecting: bool,
    pub(super) context_menu_pos: Option<Point<Pixels>>,
    pub(super) pending_paste: Option<String>,
    pub(super) find_open: bool,
    pub(super) find_input: Entity<InputState>,
    pub(super) find_matches: Vec<TerminalFindMatch>,
    pub(super) find_active_idx: usize,
    pub(super) pending_find_focus: bool,
    pub(super) renaming_tab: Option<usize>,
    pub(super) rename_input: Entity<InputState>,
    pub(super) pending_rename_focus: bool,
    pub(super) pending_focus: bool,
    pub(super) other_projects_menu_open: bool,
    was_visible: bool,
    _subscriptions: Vec<Subscription>,
}

impl TerminalDock {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let find_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Find in terminal..."));
        let rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("Tab name..."));
        let find_sub =
            cx.subscribe_in(
                &find_input,
                window,
                |this, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change => this.refresh_find_matches(cx),
                    InputEvent::PressEnter { .. } => this.step_find_match(1, cx),
                    _ => {}
                },
            );
        let rename_sub = cx.subscribe_in(
            &rename_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } | InputEvent::Blur => {
                    this.commit_rename_tab(window, cx);
                }
                _ => {}
            },
        );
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
        let focus_sub = cx.on_focus(&focus_handle, window, |this, _, cx| {
            if let Some(tab) = this.active_tab_mut() {
                tab.bell_active = false;
            }
            cx.notify();
        });
        let blur_sub = cx.on_blur(&focus_handle, window, |this, _, cx| {
            this.selecting = false;
            cx.notify();
        });
        let state_sub = cx.observe(&state, |this, state, cx| {
            let (visible, has_pending_cmd, active_pid, active_roots, live_ids, runtime) = {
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
                    is_terminal_visible_in_ui(snap),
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
                this.status_note = None;
                this.other_projects_menu_open = false;
                this.context_menu_pos = None;
                this.pending_paste = None;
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
            if visible && !this.was_visible {
                this.pending_focus = true;
            }
            if !visible && this.was_visible {
                this.context_menu_pos = None;
                this.pending_paste = None;
                this.find_matches.clear();
            }
            this.was_visible = visible;
            if visible {
                this.ensure_session_for_active_project(cx);
            }
            cx.notify();
        });

        let (was_visible, initial_pid, initial_roots) = {
            let snap = state.read(cx);
            let active_proj = snap.active_project.as_ref().filter(|p| !p.roots.is_empty());
            let pid = active_proj.map(|p| p.id.clone());
            let roots = active_proj.map(|p| {
                (
                    p.id.clone(),
                    p.roots.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
                )
            });
            (is_terminal_visible_in_ui(snap), pid, roots)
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
            viewport_geom: Rc::new(Cell::new(ViewportGeometry::default())),
            selecting: false,
            context_menu_pos: None,
            pending_paste: None,
            find_open: false,
            find_input,
            find_matches: Vec::new(),
            find_active_idx: 0,
            pending_find_focus: false,
            renaming_tab: None,
            rename_input,
            pending_rename_focus: false,
            pending_focus: was_visible,
            other_projects_menu_open: false,
            was_visible,
            _subscriptions: vec![
                key_sub, focus_sub, blur_sub, state_sub, find_sub, rename_sub,
            ],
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

    pub(crate) fn ensure_session_for_active_project(&mut self, cx: &mut Context<Self>) {
        let active_key = self.active_project_key();
        if self.registry.project_count(&active_key) == 0 {
            if self.registry.can_spawn_for(&active_key) == Err(TerminalCapacityError::GlobalLimit) {
                self.reap_oldest_exited_background_session(&active_key);
            }
            match self.registry.can_spawn_for(&active_key) {
                Ok(()) => self.spawn_session(None, cx),
                Err(cap) => {
                    if cap == TerminalCapacityError::GlobalLimit
                        && !self.registry.other_project_tabs(&active_key).is_empty()
                    {
                        self.other_projects_menu_open = true;
                    }
                    self.status_note = Some(cap.message().to_owned());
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
                self.spawn_session(None, cx);
                return;
            }
            if self.registry.project_count(&active_key) == 0 {
                self.ensure_session_for_active_project(cx);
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

    pub(super) fn select_tab(
        &mut self,
        tab_id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let project_key = self.active_project_key();
        if self.registry.select_tab(&project_key, tab_id) {
            self.other_projects_menu_open = false;
            self.context_menu_pos = None;
            self.pending_paste = None;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    pub(super) fn clear_active(&mut self, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            tab.term.selection = None;
            tab.parser.advance(&mut tab.term, b"\x1b[2J\x1b[3J\x1b[H");
            tab.term.scroll_display(Scroll::Bottom);
            cx.notify();
        }
    }

    pub(super) fn notify_input_buffer_full(&self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.push_toast("Terminal input buffer full", true);
            cx.notify();
        });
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
        if self.pending_find_focus {
            self.pending_find_focus = false;
            let input = self.find_input.clone();
            window.defer(cx, move |window, cx| {
                input.update(cx, |s, cx| s.focus(window, cx));
            });
        } else if self.pending_rename_focus {
            self.pending_rename_focus = false;
            let input = self.rename_input.clone();
            window.defer(cx, move |window, cx| {
                input.update(cx, |s, cx| s.focus(window, cx));
            });
        } else if self.pending_focus {
            self.pending_focus = false;
            if self.state.read(cx).overlay.is_none() {
                let handle = self.focus_handle.clone();
                window.defer(cx, move |window, cx| window.focus(&handle, cx));
            }
        }
        render::render_dock(self, window, cx)
    }
}
