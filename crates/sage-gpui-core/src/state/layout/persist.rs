//! Serialized, coalescing off-UI-thread writer for `WorkbenchLayout` SQLite persistence (`T1.4`).

use sage_core::sync::lock;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, LazyLock, Mutex};
use std::time::{Duration, Instant};

use sage_domain::chat::WorkbenchLayout;

use crate::runtime::BackendRuntime;

const MAX_PENDING_STORES: usize = 16;

#[derive(Default)]
struct QueueState {
    pending: HashMap<PathBuf, (BackendRuntime, WorkbenchLayout)>,
    in_flight: Option<PathBuf>,
    running: bool,
}

static LAYOUT_QUEUE: LazyLock<(Mutex<QueueState>, Condvar)> =
    LazyLock::new(|| (Mutex::new(QueueState::default()), Condvar::new()));

fn write_layout(runtime: &BackendRuntime, layout: WorkbenchLayout) {
    if let Err(err) = runtime.settings().set_workbench_layout(layout) {
        tracing::warn!(%err, "failed to persist workbench layout");
    }
}

pub(super) fn enqueue_layout(runtime: BackendRuntime, layout: WorkbenchLayout) {
    let key = runtime.browser_profile_dir();
    let mut state = lock(&LAYOUT_QUEUE.0);
    if !state.pending.contains_key(&key) && state.pending.len() >= MAX_PENDING_STORES {
        drop(state);
        return write_layout(&runtime, layout);
    }
    state.pending.insert(key, (runtime, layout));
    if state.running {
        return;
    }
    state.running = true;
    drop(state);
    if std::thread::Builder::new()
        .name("sage-layout-persist".into())
        .spawn(drain_loop)
        .is_err()
    {
        drain_loop();
    }
}

fn drain_loop() {
    loop {
        let next = {
            let mut state = lock(&LAYOUT_QUEUE.0);
            state.in_flight = None;
            let Some(key) = state.pending.keys().next().cloned() else {
                state.running = false;
                LAYOUT_QUEUE.1.notify_all();
                return;
            };
            state.in_flight = Some(key.clone());
            LAYOUT_QUEUE.1.notify_all();
            state.pending.remove(&key)
        };
        if let Some((runtime, layout)) = next {
            write_layout(&runtime, layout);
        }
    }
}

/// Waits up to 2 s for any queued or in-flight layout write for `key` to commit (`PBP-1`).
pub(super) fn flush_for(key: &Path) {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut state = lock(&LAYOUT_QUEUE.0);
    while state.pending.contains_key(key) || state.in_flight.as_deref() == Some(key) {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
            break;
        };
        state = LAYOUT_QUEUE
            .1
            .wait_timeout(state, rem)
            .unwrap_or_else(|p| p.into_inner())
            .0;
    }
}

pub(in crate::state) struct InitialLayout {
    pub window_mode: sage_domain::chat::WorkbenchWindowMode,
    pub surface_sidebar_width: f32,
    pub agent_sidebar_width: f32,
    pub editor_tool_rail_width: f32,
    pub editor_panel_height: f32,
    pub right_pane_open: bool,
    pub right_pane_expanded: bool,
    pub agent_right_pane_width: Option<f32>,
    pub agent_overview_percent: f32,
}

impl crate::state::WorkbenchState {
    pub(in crate::state) fn load_initial_layout(runtime: &BackendRuntime) -> InitialLayout {
        use sage_domain::chat::{
            AGENT_OVERVIEW_BOUNDS, AGENT_SIDEBAR_BOUNDS, EDITOR_PANEL_BOUNDS,
            EDITOR_TOOL_RAIL_BOUNDS, SURFACE_SIDEBAR_BOUNDS, WorkbenchWindowMode,
        };
        flush_for(&runtime.browser_profile_dir());
        let saved = runtime.settings().workbench_layout().ok().flatten();
        let layout = saved.unwrap_or(WorkbenchLayout {
            editor_tool_rail_width: EDITOR_TOOL_RAIL_BOUNDS.1.into(),
            window_mode: WorkbenchWindowMode::Surface,
            surface_sidebar_width: None,
            agent_sidebar_width: None,
            agent_pane_open: false,
            agent_pane_maximized: false,
            agent_pane_width: None,
            agent_overview_percent: None,
            editor_panel_height: None,
        });
        let layout = layout.normalized();
        let size = |size: Option<f64>, (_, default, _): (u16, u16, u16)| {
            size.map_or(f32::from(default), |size| size as f32)
        };
        InitialLayout {
            window_mode: layout.window_mode,
            surface_sidebar_width: size(layout.surface_sidebar_width, SURFACE_SIDEBAR_BOUNDS),
            agent_sidebar_width: size(layout.agent_sidebar_width, AGENT_SIDEBAR_BOUNDS),
            editor_tool_rail_width: layout.editor_tool_rail_width as f32,
            editor_panel_height: size(layout.editor_panel_height, EDITOR_PANEL_BOUNDS),
            right_pane_open: layout.agent_pane_open,
            right_pane_expanded: layout.agent_pane_maximized,
            agent_right_pane_width: layout.agent_pane_width.map(|width| width as f32),
            agent_overview_percent: size(layout.agent_overview_percent, AGENT_OVERVIEW_BOUNDS),
        }
    }

    pub fn persist_layout(&self) {
        let layout = WorkbenchLayout {
            editor_tool_rail_width: f64::from(self.editor_tool_rail_width),
            window_mode: self.window_mode,
            surface_sidebar_width: Some(f64::from(self.surface_sidebar_width)),
            agent_sidebar_width: Some(f64::from(self.agent_sidebar_width)),
            agent_pane_open: self.right_pane_open,
            agent_pane_maximized: self.right_pane_covers_chat(),
            agent_pane_width: self.agent_right_pane_width.map(f64::from),
            agent_overview_percent: Some(f64::from(self.agent_overview_percent)),
            editor_panel_height: Some(f64::from(self.editor_panel_height)),
        };
        enqueue_layout(self.runtime.clone(), layout);
    }

    pub fn flush_layout_persistence(&self) {
        flush_for(&self.runtime.browser_profile_dir());
    }
}
