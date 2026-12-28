mod ansi;
pub mod authority;
mod cells;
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
pub(crate) mod problems;
mod pty;
pub mod registry;
mod remote_pty;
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
    App, AppContext as _, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable as _,
    IntoElement, Pixels, Point, Render, Subscription, Task, Window,
};
use gpui_component::input::{InputEvent, InputState, TextareaState};
use sage_domain::chat::WorkbenchWindowMode;
use sage_host_protocol::id::{HostId, HostScoped};

use crate::popover::BoundsCell;
use crate::state::{RightPaneLens, WorkbenchState};

pub use self::authority::{HOME_TERMINAL_PROJECT_ID, TerminalProjectAuthority};
use self::cells::{CellMetrics, GridSize};
use self::find::TerminalFindMatch;
use self::header_menu::HeaderMenu;
use self::keys_input::runs_panel_command;
pub use self::output::OutputCommand;
use self::problems::{ProblemsEvent, ProblemsPanel};
pub use self::registry::{
    MAX_TERMINAL_TABS, MAX_TERMINALS_PER_PROJECT, TabPhase, TerminalCapacityError, TerminalSlot,
    TerminalTabRegistry,
};
use self::session::TerminalTab;
pub use self::tab_ops::TerminalCommand;
use self::vt_keys::should_intercept_before_workbench;

const FIRST_SIZE: GridSize = GridSize {
    cols: 120,
    rows: 16,
};

#[derive(Clone, Copy)]
struct ViewportGeometry {
    bounds: Bounds<Pixels>,
    cell: CellMetrics,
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

fn open_project(state: &WorkbenchState) -> Option<(String, Vec<String>)> {
    let project = state.active_project.as_ref()?;
    let folders: Vec<_> = project.roots.iter().map(|root| root.id.clone()).collect();
    (!folders.is_empty()).then(|| (project.id.clone(), folders))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum TerminalStatus {
    Starting,
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum BottomPanelTab {
    #[default]
    Terminal,
    Output,
    Problems,
}

pub struct TerminalDock {
    pub(super) state: Entity<WorkbenchState>,
    pub(super) focus_handle: FocusHandle,
    pub(super) project_authority: TerminalProjectAuthority,
    pub(super) registry: TerminalTabRegistry,
    sessions: HashMap<usize, TerminalTab>,
    pub(super) known_project_roots: HashMap<HostScoped<String>, Vec<String>>,
    pub(super) status: Option<TerminalStatus>,
    viewport_size: GridSize,
    viewport_geom: Rc<Cell<ViewportGeometry>>,
    scroll_rest: f32,
    pub(super) selecting: bool,
    pub(super) drag_select_pos: Option<Point<Pixels>>,
    pub(super) autoscroll_task: Option<Task<()>>,
    pub(super) context_menu_pos: Option<Point<Pixels>>,
    pub(super) pending_paste: Option<String>,
    pub(super) find_open: bool,
    pub(super) find_input: Entity<InputState>,
    pub(super) find_matches: Vec<TerminalFindMatch>,
    pub(super) find_active_idx: usize,
    pub(super) found_in: Option<usize>,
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
    pub(super) sleepable_tabs: HashSet<usize>,
    output: Entity<TextareaState>,
    output_feed: Option<Task<()>>,
    pub(crate) problems: Entity<ProblemsPanel>,
    pub(super) active_panel_tab: BottomPanelTab,
    last_mode: WorkbenchWindowMode,
    was_visible: bool,
    terminal_was_shown: bool,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<ProblemsEvent> for TerminalDock {}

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
            this.stop_selecting();
            this.ime_marked_text = None;
            cx.notify();
        });
        let state_sub = cx.observe(&state, |this, _, cx| this.follow_state(cx));
        let problems = cx.new(|cx| ProblemsPanel::new(state.clone(), cx));
        let problems_sub = cx.subscribe(&problems, |_, _, ev: &ProblemsEvent, cx| {
            cx.emit(ev.clone())
        });

        let shown = state.read(cx);
        let cell = CellMetrics::read(shown, window);
        let was_visible = is_terminal_visible_in_ui(shown);
        let last_mode = shown.window_mode;
        let initial_host = shown.active_host_id();
        let project = open_project(shown);
        if was_visible && (project.is_some() || last_mode != WorkbenchWindowMode::Agent) {
            let dock = cx.weak_entity();
            cx.defer(move |cx| {
                dock.update(cx, |dock, cx| dock.auto_start_session(false, cx))
                    .ok();
            });
        }
        let project_id = project.as_ref().map(|(id, _)| id.as_str());
        let project_authority = TerminalProjectAuthority::new_for_host(initial_host, project_id);
        let known_project_roots = project
            .into_iter()
            .map(|(id, roots)| (HostScoped::new(initial_host, id), roots))
            .collect();
        Self {
            state,
            focus_handle,
            project_authority,
            registry: TerminalTabRegistry::default(),
            sessions: HashMap::new(),
            known_project_roots,
            status: None,
            viewport_size: FIRST_SIZE,
            viewport_geom: Rc::new(Cell::new(ViewportGeometry {
                bounds: Bounds::default(),
                cell,
            })),
            scroll_rest: 0.0,
            selecting: false,
            drag_select_pos: None,
            autoscroll_task: None,
            context_menu_pos: None,
            pending_paste: None,
            find_open: false,
            find_input,
            find_matches: Vec::new(),
            find_active_idx: 0,
            found_in: None,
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
            problems,
            active_panel_tab: BottomPanelTab::Terminal,
            last_mode,
            was_visible,
            terminal_was_shown: was_visible,
            _subscriptions: vec![
                key_sub,
                focus_sub,
                blur_sub,
                state_sub,
                find_sub,
                rename_sub,
                problems_sub,
            ],
        }
    }

    fn follow_state(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let visible = is_terminal_visible_in_ui(state);
        let returns_from_chat = state.asks_for_covered_panel();
        let mode = state.window_mode;
        let active_host = state.active_host_id();
        let project = open_project(state);
        let runtime = state.runtime.clone();
        let containers = state.all_chat_containers();
        let mut live_ids: Vec<_> = containers.map(|project| project.id.clone()).collect();
        live_ids.extend(project.iter().map(|(id, _)| id.clone()));

        let project_id = project.as_ref().map(|(id, _)| id.as_str());
        let project_switched = self
            .project_authority
            .sync_host_project(active_host, project_id)
            .is_some();
        if project_switched {
            self.pending_focus = false;
            self.status = None;
            self.close_popups();
        }
        let can_auto_start = project.is_some() || mode != WorkbenchWindowMode::Agent;
        if let Some((id, folders)) = project {
            let key = HostScoped::new(active_host, id.clone());
            let known = self.known_project_roots.get(&key);
            let has_lost_one = |known: &Vec<String>| known.iter().any(|id| !folders.contains(id));
            if known.is_some_and(has_lost_one) {
                self.project_authority.reload_host_project(active_host, &id);
                self.reap_project_sessions(active_host, &id, &runtime);
            }
            self.known_project_roots.insert(key, folders);
        }
        for removed in self
            .project_authority
            .reconcile_live_host_projects(active_host, &live_ids)
        {
            self.auto_started_projects
                .remove(&HostScoped::new(active_host, removed.clone()));
            self.reap_project_sessions(active_host, &removed, &runtime);
        }
        if self.state.read(cx).pending_terminal_command.is_some() {
            let pending = self
                .state
                .update(cx, |state, _| state.pending_terminal_command.take());
            if let Some(pending) = pending {
                self.run_command(&pending.command, cx);
            }
        }
        if mode != WorkbenchWindowMode::Editor && self.last_mode == WorkbenchWindowMode::Editor {
            self.leave_editor_mode(visible);
        }
        self.last_mode = mode;
        let terminal_shown = visible && self.terminal_on_top(cx);
        let terminal_was_shown = std::mem::replace(&mut self.terminal_was_shown, terminal_shown);
        if terminal_shown && (!terminal_was_shown || project_switched || returns_from_chat) {
            let focus_after = !project_switched && (!self.was_visible || returns_from_chat);
            if can_auto_start {
                self.auto_start_session(focus_after, cx);
            }
            self.pending_focus |= focus_after;
        }
        if !visible || mode == WorkbenchWindowMode::Agent {
            self.output_feed = None;
        }
        if !visible && self.was_visible {
            self.pending_focus = false;
            self.close_popups();
            self.find_matches.clear();
        }
        self.was_visible = visible;
        self.sync_problems_active(cx);
        cx.notify();
    }

    fn terminal_on_top(&self, cx: &App) -> bool {
        self.active_panel_tab == BottomPanelTab::Terminal
            || self.state.read(cx).window_mode == WorkbenchWindowMode::Agent
    }

    fn active_host_id(&self) -> HostId {
        self.project_authority.active_host_id()
    }

    fn active_project_key(&self) -> String {
        self.project_authority.active_project_key()
    }

    fn active_shell_is_starting(&self) -> bool {
        let tab_id = self.active_tab_id();
        tab_id.is_some_and(|tab_id| self.registry.is_starting(tab_id))
    }

    fn active_tab(&self) -> Option<&TerminalTab> {
        self.sessions.get(&self.active_tab_id()?)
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
            if self.active_panel_tab != BottomPanelTab::Terminal {
                self.active_panel_tab = BottomPanelTab::Terminal;
                self.sync_problems_active(cx);
            }
        }
        let output_shown = self.was_visible && !self.terminal_on_top(cx) && self.output_on_top();
        if output_shown && self.output_feed.is_none() {
            self.follow_git_commands(window, cx);
        }
        if self.find_open && self.found_in != self.active_tab_id() {
            self.refresh_find_matches(true, cx);
        }
        self.return_focus_from_closed_menu(window, cx);
        let finds = std::mem::take(&mut self.pending_find_focus);
        let renames = !finds && std::mem::take(&mut self.pending_rename_focus);
        let focuses = std::mem::take(&mut self.pending_focus);
        let target = if finds {
            Some(self.find_input.focus_handle(cx))
        } else if renames {
            Some(self.rename_input.focus_handle(cx))
        } else {
            let is_ready = focuses
                && self.state.read(cx).overlay.is_none()
                && !self.find_open
                && self.renaming_tab.is_none()
                && (self.active_shell_is_starting()
                    || self.active_tab().is_some_and(|tab| !tab.ended));
            is_ready.then(|| self.focus_handle.clone())
        };
        if let Some(target) = target {
            window.defer(cx, move |window, cx| window.focus(&target, cx));
        }
        render::render_dock(self, window, cx)
    }
}
