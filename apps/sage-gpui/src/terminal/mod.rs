//! GPU-native integrated terminal hosted in the Agent right pane (`RightPaneLens::Terminal`)
//! and the Editor bottom dock (`T1`–`T5`).

mod ansi;
pub mod authority;
pub mod events;
pub mod find;
mod grid_paint;
mod header;
mod header_menu;
mod input;
mod keys_input;
pub mod links;
mod menu;
mod output;
mod pty;
pub mod registry;
mod render;
pub mod selection;
mod session;
mod sleep;
mod tab_list;
mod tab_ops;
pub mod vt_keys;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, AppContext as _, Context, Entity, FocusHandle, Focusable as _, IntoElement, Pixels, Point,
    Render, Size, Subscription, Task, Window, px,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use sage_domain::chat::WorkbenchWindowMode;
use sage_host_protocol::id::{HostId, HostScoped};

use crate::popover::BoundsCell;
use crate::state::{RightPaneLens, WorkbenchState};

pub use self::authority::{HOME_TERMINAL_PROJECT_ID, TerminalProjectAuthority};
pub use self::events::{TerminalEventListener, TerminalUiEvent};
use self::find::TerminalFindMatch;
use self::header_menu::HeaderMenu;
use self::keys_input::runs_panel_command;
pub use self::output::OutputCommand;
pub use self::registry::{
    CompleteSpawnOutcome, LiveTabSlot, MAX_TERMINAL_TABS, MAX_TERMINALS_PER_PROJECT, PendingSpawn,
    TerminalCapacityError, TerminalTabRegistry,
};
use self::session::TerminalTab;
pub use self::tab_ops::TerminalCommand;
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
        WorkbenchWindowMode::Surface => false,
        WorkbenchWindowMode::Agent => {
            state.right_pane_open && state.right_pane_lens == RightPaneLens::Terminal
        }
        WorkbenchWindowMode::Editor => state.terminal_open,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TerminalStatus {
    Starting,
    Error(String),
}

pub struct TerminalDock {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) focus_handle: FocusHandle,
    pub(super) project_authority: TerminalProjectAuthority,
    pub(super) registry: TerminalTabRegistry,
    sessions: HashMap<usize, TerminalTab>,
    pub(super) known_project_roots: HashMap<HostScoped<String>, Vec<String>>,
    pub(super) status: Option<TerminalStatus>,
    pub(super) viewport_cols: u16,
    pub(super) viewport_rows: u16,
    pub(super) viewport_geom: Rc<Cell<ViewportGeometry>>,
    pub(super) selecting: bool,
    pub(super) drag_select_pos: Option<Point<Pixels>>,
    pub(super) autoscroll_task: Option<Task<()>>,
    pub(super) context_menu_pos: Option<Point<Pixels>>,
    pub(super) pending_paste: Option<String>,
    pub(super) find_open: bool,
    pub(super) find_input: Entity<InputState>,
    pub(super) find_matches: Vec<TerminalFindMatch>,
    pub(super) find_active_idx: usize,
    pub(super) find_refresh_pending: bool,
    pub(super) pending_find_focus: bool,
    pub(super) renaming_tab: Option<usize>,
    pub(super) rename_input: Entity<InputState>,
    pub(super) pending_rename_focus: bool,
    pub(super) pending_focus: bool,
    pub(super) terminal_focused: bool,
    pub(super) last_osc52_write: Option<Instant>,
    header_menu: Option<HeaderMenu>,
    menu_focus: FocusHandle,
    pub(super) shell_menu_button: BoundsCell,
    pub(super) auto_started_projects: HashSet<HostScoped<String>>,
    pub(super) ime_marked_text: Option<String>,
    /// Editor-spawned tabs with no user input yet; retired when leaving Editor mode.
    pub(super) sleepable_tabs: HashSet<usize>,
    output: Entity<TextareaState>,
    output_feed: Option<Task<()>>,
    last_mode: WorkbenchWindowMode,
    was_visible: bool,
    _subscriptions: Vec<Subscription>,
}

impl TerminalDock {
    pub fn new(state: Entity<WorkbenchState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus_handle = cx.focus_handle();
        let find_input = cx.new(|cx| InputState::new(window, cx).placeholder("Find in terminal…"));
        let rename_input = cx.new(|cx| InputState::new(window, cx).placeholder("Tab name…"));
        let find_sub =
            cx.subscribe_in(
                &find_input,
                window,
                |this, _, ev: &InputEvent, _, cx| match ev {
                    InputEvent::Change => this.refresh_find_matches(true, cx),
                    InputEvent::PressEnter { .. } => this.step_find_match(1, cx),
                    _ => {}
                },
            );
        let rename_sub = cx.subscribe_in(
            &rename_input,
            window,
            |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { .. } => this.commit_rename_tab(true, window, cx),
                InputEvent::Blur => this.commit_rename_tab(false, window, cx),
                _ => {}
            },
        );
        let weak = cx.weak_entity();
        let interceptor_focus = focus_handle.clone();
        let key_sub = cx.intercept_keystrokes(move |event, window, cx| {
            if !interceptor_focus.is_focused(window)
                || runs_panel_command(&event.keystroke, cx)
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
            this.terminal_focused = true;
            if let Some(tab) = this.active_tab_mut() {
                tab.bell_active = false;
            }
            cx.notify();
        });
        let blur_sub = cx.on_blur(&focus_handle, window, |this, _, cx| {
            this.terminal_focused = false;
            this.selecting = false;
            this.drag_select_pos = None;
            this.autoscroll_task = None;
            this.ime_marked_text = None;
            cx.notify();
        });
        let state_sub = cx.observe(&state, |this, state, cx| {
            this.sync_from_workbench_state(&state, cx);
        });

        let (was_visible, initial_mode, initial_host, initial_pid, initial_roots) = {
            let snap = state.read(cx);
            let active_proj = snap.active_project.as_ref().filter(|p| !p.roots.is_empty());
            let pid = active_proj.map(|p| p.id.clone());
            let roots = active_proj.map(|p| {
                (
                    p.id.clone(),
                    p.roots.iter().map(|r| r.id.clone()).collect::<Vec<_>>(),
                )
            });
            (
                is_terminal_visible_in_ui(snap),
                snap.window_mode,
                snap.active_host_id(),
                pid,
                roots,
            )
        };
        let initial_is_agent = initial_mode == WorkbenchWindowMode::Agent;
        if was_visible && (initial_pid.is_some() || !initial_is_agent) {
            let init_weak = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = init_weak.update(cx, |this, cx| {
                    this.auto_start_session_for_active_project(false, cx);
                });
            });
        }
        let mut known_project_roots = HashMap::new();
        if let Some((pid, roots)) = initial_roots {
            known_project_roots.insert(HostScoped::new(initial_host, pid), roots);
        }
        Self {
            state,
            focus_handle,
            project_authority: TerminalProjectAuthority::new_for_host(
                initial_host,
                initial_pid.as_deref(),
            ),
            registry: TerminalTabRegistry::new(),
            sessions: HashMap::new(),
            known_project_roots,
            status: None,
            viewport_cols: DEFAULT_COLS,
            viewport_rows: DEFAULT_ROWS,
            viewport_geom: Rc::new(Cell::new(ViewportGeometry::default())),
            selecting: false,
            drag_select_pos: None,
            autoscroll_task: None,
            context_menu_pos: None,
            pending_paste: None,
            find_open: false,
            find_input,
            find_matches: Vec::new(),
            find_active_idx: 0,
            find_refresh_pending: false,
            pending_find_focus: false,
            renaming_tab: None,
            rename_input,
            pending_rename_focus: false,
            pending_focus: false,
            terminal_focused: false,
            last_osc52_write: None,
            header_menu: None,
            menu_focus: cx.focus_handle(),
            shell_menu_button: BoundsCell::default(),
            auto_started_projects: HashSet::new(),
            ime_marked_text: None,
            sleepable_tabs: HashSet::new(),
            output: Self::new_output(window, cx),
            output_feed: None,
            last_mode: initial_mode,
            was_visible,
            _subscriptions: vec![
                key_sub, focus_sub, blur_sub, state_sub, find_sub, rename_sub,
            ],
        }
    }

    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus_handle.clone()
    }

    pub(crate) fn has_focus(&self, window: &Window, cx: &App) -> bool {
        self.focus_handle.is_focused(window) || self.output.focus_handle(cx).is_focused(window)
    }

    pub(crate) fn is_focus_handle(&self, handle: &FocusHandle, cx: &App) -> bool {
        self.focus_handle == *handle || self.output.focus_handle(cx) == *handle
    }

    fn active_host_id(&self) -> HostId {
        self.project_authority.active_host_id()
    }

    fn active_project_key(&self) -> String {
        self.project_authority.active_project_key()
    }

    fn active_shell_is_starting(&self) -> bool {
        self.active_tab_id()
            .is_some_and(|id| self.registry.is_pending(id))
    }

    fn active_tab(&self) -> Option<&TerminalTab> {
        let id = self.active_tab_id()?;
        self.sessions.get(&id)
    }

    fn active_tab_mut(&mut self) -> Option<&mut TerminalTab> {
        let id = self.active_tab_id()?;
        self.sessions.get_mut(&id)
    }
}

impl Render for TerminalDock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.pending_focus {
            self.output_feed = None;
        }
        self.return_focus_from_closed_menu(window, cx);
        if self.pending_find_focus {
            (self.pending_find_focus, self.pending_focus) = (false, false);
            let input = self.find_input.clone();
            window.defer(cx, move |w, cx| input.update(cx, |s, cx| s.focus(w, cx)));
        } else if self.pending_rename_focus {
            (self.pending_rename_focus, self.pending_focus) = (false, false);
            let input = self.rename_input.clone();
            window.defer(cx, move |w, cx| input.update(cx, |s, cx| s.focus(w, cx)));
        } else if self.pending_focus {
            self.pending_focus = false;
            if self.state.read(cx).overlay.is_none()
                && !self.find_open
                && self.renaming_tab.is_none()
                && (self.active_shell_is_starting() || self.active_tab().is_some_and(|t| !t.ended))
            {
                let handle = self.focus_handle.clone();
                window.defer(cx, move |w, cx| w.focus(&handle, cx));
            }
        }
        render::render_dock(self, window, cx)
    }
}
