use std::{
    sync::{Condvar, Mutex, OnceLock},
    time::{Duration, Instant},
};

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LaunchMilestone {
    SetupStart,
    DbReady,
    BackendReady,
    WindowBuilt,
    NavigationStart,
    FirstPaint,
    FirstInteractive,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LaunchTraceSnapshot {
    pub process_age_before_rust_ms: u64,
    pub process_start_ms: Option<u64>,
    pub setup_start_ms: Option<u64>,
    pub db_ready_ms: Option<u64>,
    pub backend_ready_ms: Option<u64>,
    pub window_built_ms: Option<u64>,
    pub navigation_start_ms: Option<u64>,
    pub first_paint_ms: Option<u64>,
    pub first_interactive_ms: Option<u64>,
    pub parallel_prep_ms: Option<u64>,
}

#[derive(Debug)]
struct LaunchTraceState {
    origin: Instant,
    process_age_before_rust_ms: u64,
    snapshot: LaunchTraceSnapshot,
    summary_logged: bool,
}

impl LaunchTraceState {
    fn new(process_age_before_rust_ms: u64) -> Self {
        Self {
            origin: Instant::now(),
            process_age_before_rust_ms,
            snapshot: LaunchTraceSnapshot {
                process_age_before_rust_ms,
                process_start_ms: Some(0),
                ..LaunchTraceSnapshot::default()
            },
            summary_logged: false,
        }
    }

    fn elapsed_ms(&self) -> u64 {
        let rust_ms = u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.process_age_before_rust_ms.saturating_add(rust_ms)
    }

    fn record_at(&mut self, milestone: LaunchMilestone, at_ms: u64) -> bool {
        let slot = match milestone {
            LaunchMilestone::SetupStart => &mut self.snapshot.setup_start_ms,
            LaunchMilestone::DbReady => &mut self.snapshot.db_ready_ms,
            LaunchMilestone::BackendReady => &mut self.snapshot.backend_ready_ms,
            LaunchMilestone::WindowBuilt => &mut self.snapshot.window_built_ms,
            LaunchMilestone::NavigationStart => &mut self.snapshot.navigation_start_ms,
            LaunchMilestone::FirstPaint => &mut self.snapshot.first_paint_ms,
            LaunchMilestone::FirstInteractive => &mut self.snapshot.first_interactive_ms,
        };
        if slot.is_some() {
            return false;
        }
        *slot = Some(at_ms);
        true
    }

    fn record(&mut self, milestone: LaunchMilestone) -> Option<LaunchTraceSnapshot> {
        let now_ms = self.elapsed_ms();
        let inserted = self.record_at(milestone, now_ms);
        if inserted && milestone == LaunchMilestone::FirstInteractive && !self.summary_logged {
            self.summary_logged = true;
            return Some(self.snapshot.clone());
        }
        None
    }
}

static TRACE: OnceLock<Mutex<LaunchTraceState>> = OnceLock::new();
static FIRST_PAINT_GATE: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();

fn first_paint_gate() -> &'static (Mutex<bool>, Condvar) {
    FIRST_PAINT_GATE.get_or_init(|| (Mutex::new(false), Condvar::new()))
}

/// Blocks the calling background thread until `LaunchMilestone::FirstPaint` (or
/// `FirstInteractive`) is marked, or until `timeout` elapses.
pub(crate) fn wait_for_first_paint(timeout: Duration) {
    let (lock, condvar) = first_paint_gate();
    let guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if *guard {
        return;
    }
    let _ = condvar.wait_timeout_while(guard, timeout, |painted| !*painted);
}

fn notify_first_paint() {
    let (lock, condvar) = first_paint_gate();
    let mut painted = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !*painted {
        *painted = true;
        condvar.notify_all();
    }
}

fn state() -> &'static Mutex<LaunchTraceState> {
    TRACE.get_or_init(|| Mutex::new(LaunchTraceState::new(measure_process_age_ms())))
}

pub(crate) fn init() {
    let _ = state();
}

pub(crate) fn mark(milestone: LaunchMilestone) {
    if matches!(
        milestone,
        LaunchMilestone::FirstPaint | LaunchMilestone::FirstInteractive
    ) {
        notify_first_paint();
    }
    let (elapsed_ms, summary) = {
        let Ok(mut guard) = state().lock() else {
            return;
        };
        let elapsed_ms = guard.origin.elapsed().as_millis() as u64;
        (elapsed_ms, guard.record(milestone))
    };
    tracing::info!(
        target: "sage_launch",
        milestone = ?milestone,
        elapsed_ms,
        "launch_trace milestone"
    );
    if let Some(snapshot) = summary {
        tracing::info!(
            process_age_ms = snapshot.process_age_before_rust_ms,
            setup_ms = snapshot.setup_start_ms,
            db_ready_ms = snapshot.db_ready_ms,
            backend_ready_ms = snapshot.backend_ready_ms,
            window_built_ms = snapshot.window_built_ms,
            navigation_start_ms = snapshot.navigation_start_ms,
            first_paint_ms = snapshot.first_paint_ms,
            first_interactive_ms = snapshot.first_interactive_ms,
            parallel_prep_ms = snapshot.parallel_prep_ms,
            "launch_trace first interactive milestone"
        );
    }
}

pub(crate) fn record_parallel_prep_ms(elapsed_ms: u64) {
    if let Ok(mut guard) = state().lock()
        && guard.snapshot.parallel_prep_ms.is_none()
    {
        guard.snapshot.parallel_prep_ms = Some(elapsed_ms);
    }
}

pub(crate) fn snapshot() -> LaunchTraceSnapshot {
    state()
        .lock()
        .map(|guard| guard.snapshot.clone())
        .unwrap_or_default()
}

pub(crate) fn parse_frontend_milestone(name: &str) -> Result<LaunchMilestone, String> {
    match name {
        "navigation_start" => Ok(LaunchMilestone::NavigationStart),
        "first_paint" => Ok(LaunchMilestone::FirstPaint),
        "first_interactive" => Ok(LaunchMilestone::FirstInteractive),
        _ => Err(format!("unknown launch milestone: {name}")),
    }
}

#[tauri::command]
pub(crate) fn mark_frontend_launch_milestone(
    milestone: String,
) -> Result<LaunchTraceSnapshot, String> {
    let parsed = parse_frontend_milestone(&milestone)?;
    mark(parsed);
    Ok(snapshot())
}

#[cfg(any(windows, test))]
fn filetime_delta_ms(created_100ns: u64, now_100ns: u64) -> u64 {
    now_100ns.saturating_sub(created_100ns) / 10_000
}

#[cfg(windows)]
fn measure_process_age_ms() -> u64 {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::{
            SystemInformation::GetSystemTimeAsFileTime,
            Threading::{GetCurrentProcess, GetProcessTimes},
        },
    };

    let mut creation = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut kernel = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut user = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut now = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: All five pointers are valid initialized stack `FILETIME` structs;
    // `GetCurrentProcess()` returns the current process pseudo-handle.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut creation,
            &mut exit,
            &mut kernel,
            &mut user,
        )
    };
    if ok == 0 {
        return 0;
    }
    // SAFETY: `now` points to a valid initialized stack `FILETIME` struct.
    unsafe { GetSystemTimeAsFileTime(&mut now) };
    let to_u64 = |ft: FILETIME| ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
    filetime_delta_ms(to_u64(creation), to_u64(now))
}

#[cfg(not(windows))]
fn measure_process_age_ms() -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_write_wins_per_milestone_and_rejects_unknown_frontend_names() {
        let mut recorder = LaunchTraceState::new(42);
        assert_eq!(recorder.snapshot.process_start_ms, Some(0));
        assert_eq!(recorder.snapshot.process_age_before_rust_ms, 42);
        assert!(recorder.record_at(LaunchMilestone::SetupStart, 55));
        assert!(!recorder.record_at(LaunchMilestone::SetupStart, 999));
        assert_eq!(recorder.snapshot.setup_start_ms, Some(55));
        assert!(recorder.record_at(LaunchMilestone::FirstPaint, 220));
        assert_eq!(
            parse_frontend_milestone("first_paint"),
            Ok(LaunchMilestone::FirstPaint)
        );
        assert_eq!(
            parse_frontend_milestone("first_interactive"),
            Ok(LaunchMilestone::FirstInteractive)
        );
        assert!(parse_frontend_milestone("arbitrary").is_err());
    }

    #[test]
    fn filetime_delta_converts_100ns_ticks_and_saturates() {
        assert_eq!(filetime_delta_ms(1_000_000, 3_500_000), 250);
        assert_eq!(filetime_delta_ms(500, 100), 0);
    }
}
