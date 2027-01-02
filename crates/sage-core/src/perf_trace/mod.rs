//! Opt-in L0 native action trace recorder (`#1383`).
//!
//! Correlates user actions from `Input` through `RequestQueue`, `TransportWire`,
//! `HostWorker`, `SqliteRead`, `Projection`, `UiApply`, and `FirstGpuiFrame`
//! using opaque numeric `ActionId`s. Disabled by default with a single relaxed
//! atomic load on the hot path and zero heap allocations when off.
//!
//! Privacy invariant: the serialized schema contains only closed enums, opaque
//! numeric action IDs, durations, and byte counts — never file paths, hostnames,
//! prompt/message text, credentials, or stable user/project/chat identifiers.

mod cpu;
mod recorder;
mod report;
mod state;
mod types;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

pub use self::cpu::{ThreadCpuMark, current_thread_cpu_us};
pub use self::recorder::{ActionLifecycleGuard, ActionSpanGuard, ActionTraceRecorder};
pub use self::report::{KindSummary, StageStats, TraceReport};
pub use self::types::{
    ActionId, ActionKind, ActionOutcome, ActionTraceRecord, HostLocality, MAX_IN_FLIGHT_ACTIONS,
    MAX_SPANS_PER_ACTION, MAX_TRACE_ACTIONS, PERF_TRACE_ENV_VAR, PerfTraceError, SpanRecord,
    TRACE_REPORT_SCHEMA_VERSION, TraceStage, WireTraceSpan,
};

static GLOBAL_ENABLED: AtomicBool = AtomicBool::new(false);
static GLOBAL_RECORDER: OnceLock<Arc<ActionTraceRecorder>> = OnceLock::new();

pub fn global_recorder() -> &'static Arc<ActionTraceRecorder> {
    GLOBAL_RECORDER.get_or_init(|| Arc::new(ActionTraceRecorder::new_disabled(MAX_TRACE_ACTIONS)))
}

#[inline]
pub fn is_enabled() -> bool {
    GLOBAL_ENABLED.load(Ordering::Relaxed)
}

pub fn init_from_env() -> bool {
    let Ok(raw) = std::env::var(PERF_TRACE_ENV_VAR) else {
        return false;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    init_with_output_path(PathBuf::from(trimmed));
    true
}

pub fn init_with_output_path(path: impl Into<PathBuf>) {
    let recorder = global_recorder();
    recorder.set_output_path(Some(path.into()));
    recorder.set_enabled(true);
    GLOBAL_ENABLED.store(true, Ordering::Release);
}

pub fn enable_global_in_memory() {
    let recorder = global_recorder();
    recorder.set_enabled(true);
    GLOBAL_ENABLED.store(true, Ordering::Release);
}

pub fn disable_global() {
    GLOBAL_ENABLED.store(false, Ordering::Release);
    if let Some(recorder) = GLOBAL_RECORDER.get() {
        recorder.set_enabled(false);
    }
}

#[inline]
pub fn begin_action(kind: ActionKind, locality: HostLocality) -> Option<ActionId> {
    if !is_enabled() {
        return None;
    }
    global_recorder().begin_action(kind, locality)
}

#[inline]
pub fn begin_action_guard(kind: ActionKind, locality: HostLocality) -> ActionLifecycleGuard {
    if !is_enabled() {
        return ActionLifecycleGuard::inactive();
    }
    global_recorder().begin_action_guard(kind, locality)
}

#[inline]
pub fn enter_stage(action_id: Option<ActionId>, stage: TraceStage) -> ActionSpanGuard {
    if !is_enabled() {
        return ActionSpanGuard::inactive();
    }
    match action_id {
        Some(id) => global_recorder().enter_stage(id, stage),
        None => ActionSpanGuard::inactive(),
    }
}

#[inline]
pub fn record_wire_spans(action_id: Option<ActionId>, spans: &[WireTraceSpan]) {
    if !is_enabled() {
        return;
    }
    if let Some(id) = action_id {
        global_recorder().record_wire_spans(id, spans);
    }
}

#[inline]
pub fn mark_first_frame(action_id: Option<ActionId>) -> Option<u64> {
    if !is_enabled() {
        return None;
    }
    global_recorder().mark_first_frame(action_id?)
}

#[inline]
pub fn complete_action(action_id: Option<ActionId>, outcome: ActionOutcome) -> bool {
    if !is_enabled() {
        return false;
    }
    match action_id {
        Some(id) => global_recorder().complete_action(id, outcome),
        None => false,
    }
}

pub fn flush_global_report() -> Result<Option<PathBuf>, PerfTraceError> {
    let Some(recorder) = GLOBAL_RECORDER.get() else {
        return Ok(None);
    };
    let Some(path) = recorder.output_path() else {
        return Ok(None);
    };
    recorder.write_report(&path)?;
    Ok(Some(path))
}
