use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use super::cpu::{ThreadCpuMark, duration_us};
use super::report::{TraceReport, build_report, encode_report_json, write_report_json};
use super::state::{GuardSpanInput, InFlightAction, RecorderState, finalize_in_flight};
use super::types::{
    ActionId, ActionKind, ActionOutcome, HostLocality, PerfTraceError, SpanRecord, TraceStage,
    WireTraceSpan,
};

pub struct ActionTraceRecorder {
    enabled: AtomicBool,
    next_id: AtomicU64,
    state: Mutex<RecorderState>,
}

impl ActionTraceRecorder {
    pub fn new(max_actions: usize) -> Self {
        Self::with_enabled(max_actions, true)
    }

    pub fn new_disabled(max_actions: usize) -> Self {
        Self::with_enabled(max_actions, false)
    }

    fn with_enabled(max_actions: usize, enabled: bool) -> Self {
        Self {
            enabled: AtomicBool::new(enabled),
            next_id: AtomicU64::new(1),
            state: Mutex::new(RecorderState::new(max_actions)),
        }
    }

    #[inline]
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
    }

    pub fn set_output_path(&self, path: Option<PathBuf>) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .output_path = path;
    }

    pub fn output_path(&self) -> Option<PathBuf> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .output_path
            .clone()
    }

    pub fn in_flight_count(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .in_flight
            .len()
    }

    pub fn in_flight_order_len(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .in_flight_order
            .len()
    }

    pub fn reset(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let max_actions = state.max_actions;
        let output_path = state.output_path.take();
        *state = RecorderState::new(max_actions);
        state.output_path = output_path;
        self.next_id.store(1, Ordering::Relaxed);
    }

    #[inline]
    pub fn begin_action(&self, kind: ActionKind, locality: HostLocality) -> Option<ActionId> {
        if !self.is_enabled() {
            return None;
        }
        let id = ActionId(self.next_id.fetch_add(1, Ordering::Relaxed));
        let now = Instant::now();
        let cpu_start = ThreadCpuMark::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.evict_excess_in_flight(now);
        let started_offset_us = duration_us(now.saturating_duration_since(state.epoch));
        state.in_flight_order.push_back(id);
        state.in_flight.insert(
            id,
            InFlightAction {
                action_id: id,
                kind,
                locality,
                started_at: now,
                started_offset_us,
                cpu_start,
                first_frame_us: None,
                logical_bytes: 0,
                wire_bytes: 0,
                dropped_spans: 0,
                spans: Vec::new(),
            },
        );
        Some(id)
    }

    pub fn begin_action_guard(
        self: &Arc<Self>,
        kind: ActionKind,
        locality: HostLocality,
    ) -> ActionLifecycleGuard {
        match self.begin_action(kind, locality) {
            Some(action_id) => ActionLifecycleGuard {
                recorder: Some(Arc::clone(self)),
                action_id: Some(action_id),
                finalized: false,
            },
            None => ActionLifecycleGuard::inactive(),
        }
    }

    pub fn enter_stage(
        self: &Arc<Self>,
        action_id: ActionId,
        stage: TraceStage,
    ) -> ActionSpanGuard {
        if !self.is_enabled() {
            return ActionSpanGuard::inactive();
        }
        ActionSpanGuard {
            recorder: Some(Arc::clone(self)),
            action_id,
            stage,
            started_at: Some(Instant::now()),
            cpu_start: ThreadCpuMark::now(),
            finished: false,
        }
    }

    pub fn record_span(&self, action_id: ActionId, span: SpanRecord) {
        if !self.is_enabled() {
            return;
        }
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push_span(action_id, span);
    }

    pub fn record_wire_spans(&self, action_id: ActionId, spans: &[WireTraceSpan]) {
        if !self.is_enabled() || spans.is_empty() {
            return;
        }
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(started_at) = state.in_flight.get(&action_id).map(|e| e.started_at) else {
            return;
        };
        let base_offset = duration_us(now.saturating_duration_since(started_at));
        for wire in spans {
            state.push_span(
                action_id,
                SpanRecord {
                    stage: wire.stage,
                    started_offset_us: base_offset.saturating_sub(wire.elapsed_us),
                    elapsed_us: wire.elapsed_us,
                    cpu_us: wire.cpu_us,
                    logical_bytes: wire.logical_bytes,
                    wire_bytes: wire.wire_bytes,
                    cancelled: false,
                },
            );
        }
    }

    pub fn mark_first_frame(&self, action_id: ActionId) -> Option<u64> {
        if !self.is_enabled() {
            return None;
        }
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let entry = state.in_flight.get_mut(&action_id)?;
        if let Some(existing) = entry.first_frame_us {
            return Some(existing);
        }
        let elapsed_us = duration_us(now.saturating_duration_since(entry.started_at));
        entry.first_frame_us = Some(elapsed_us);
        state.push_span(
            action_id,
            SpanRecord {
                stage: TraceStage::FirstGpuiFrame,
                started_offset_us: elapsed_us,
                elapsed_us: 0,
                cpu_us: None,
                logical_bytes: 0,
                wire_bytes: 0,
                cancelled: false,
            },
        );
        Some(elapsed_us)
    }

    pub fn complete_action(&self, action_id: ActionId, outcome: ActionOutcome) -> bool {
        if !self.is_enabled() {
            return false;
        }
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = state.in_flight.remove(&action_id) else {
            return false;
        };
        state.prune_in_flight_order();
        let record = finalize_in_flight(entry, outcome, now, true);
        state.push_completed(record);
        true
    }

    pub fn complete_at_first_frame(&self, action_id: ActionId) -> bool {
        if !self.is_enabled() {
            return false;
        }
        let _ = self.mark_first_frame(action_id);
        self.complete_action(action_id, ActionOutcome::Completed)
    }

    pub fn complete_expecting_frame(&self, action_id: ActionId) -> bool {
        if !self.is_enabled() {
            return false;
        }
        let now = Instant::now();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = state.in_flight.remove(&action_id) else {
            return false;
        };
        state.prune_in_flight_order();
        let outcome = if entry.first_frame_us.is_some() {
            ActionOutcome::Completed
        } else {
            ActionOutcome::MissingFrame
        };
        let record = finalize_in_flight(entry, outcome, now, true);
        state.push_completed(record);
        true
    }

    pub fn snapshot_report(&self) -> TraceReport {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        build_report(
            state.completed.iter().cloned().collect(),
            state.dropped_actions,
            state.dropped_spans,
        )
    }

    pub fn export_json(&self) -> Result<String, PerfTraceError> {
        encode_report_json(&self.snapshot_report())
    }

    pub fn write_report(&self, path: &Path) -> Result<(), PerfTraceError> {
        write_report_json(&self.snapshot_report(), path)
    }

    fn record_guard_span(&self, input: GuardSpanInput) {
        let now = Instant::now();
        let cpu_us = input.cpu_start.and_then(ThreadCpuMark::elapsed_us);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(action_started) = state.in_flight.get(&input.action_id).map(|e| e.started_at)
        else {
            return;
        };
        state.push_span(
            input.action_id,
            SpanRecord {
                stage: input.stage,
                started_offset_us: duration_us(
                    input.started_at.saturating_duration_since(action_started),
                ),
                elapsed_us: duration_us(now.saturating_duration_since(input.started_at)),
                cpu_us,
                logical_bytes: input.logical_bytes,
                wire_bytes: input.wire_bytes,
                cancelled: input.cancelled,
            },
        );
    }
}

pub struct ActionSpanGuard {
    recorder: Option<Arc<ActionTraceRecorder>>,
    action_id: ActionId,
    stage: TraceStage,
    started_at: Option<Instant>,
    cpu_start: Option<ThreadCpuMark>,
    finished: bool,
}

impl ActionSpanGuard {
    pub(super) fn inactive() -> Self {
        Self {
            recorder: None,
            action_id: ActionId(0),
            stage: TraceStage::Input,
            started_at: None,
            cpu_start: None,
            finished: true,
        }
    }

    pub fn finish(mut self, logical_bytes: u64, wire_bytes: u64) {
        self.finished = true;
        if let (Some(recorder), Some(started_at)) = (self.recorder.take(), self.started_at) {
            recorder.record_guard_span(GuardSpanInput {
                action_id: self.action_id,
                stage: self.stage,
                started_at,
                cpu_start: self.cpu_start,
                logical_bytes,
                wire_bytes,
                cancelled: false,
            });
        }
    }
}

impl Drop for ActionSpanGuard {
    fn drop(&mut self) {
        if !self.finished
            && let (Some(recorder), Some(started_at)) = (self.recorder.take(), self.started_at)
        {
            recorder.record_guard_span(GuardSpanInput {
                action_id: self.action_id,
                stage: self.stage,
                started_at,
                cpu_start: self.cpu_start,
                logical_bytes: 0,
                wire_bytes: 0,
                cancelled: true,
            });
        }
    }
}

pub struct ActionLifecycleGuard {
    recorder: Option<Arc<ActionTraceRecorder>>,
    action_id: Option<ActionId>,
    finalized: bool,
}

impl ActionLifecycleGuard {
    pub(super) fn inactive() -> Self {
        Self {
            recorder: None,
            action_id: None,
            finalized: true,
        }
    }

    pub const fn action_id(&self) -> Option<ActionId> {
        self.action_id
    }

    pub fn mark_first_frame(&self) -> Option<u64> {
        self.recorder.as_ref()?.mark_first_frame(self.action_id?)
    }

    pub fn complete(mut self, outcome: ActionOutcome) -> bool {
        self.finalized = true;
        match (self.recorder.take(), self.action_id) {
            (Some(recorder), Some(id)) => recorder.complete_action(id, outcome),
            _ => false,
        }
    }

    pub fn complete_at_first_frame(mut self) -> bool {
        self.finalized = true;
        match (self.recorder.take(), self.action_id) {
            (Some(recorder), Some(id)) => recorder.complete_at_first_frame(id),
            _ => false,
        }
    }
}

impl Drop for ActionLifecycleGuard {
    fn drop(&mut self) {
        if !self.finalized
            && let (Some(recorder), Some(id)) = (self.recorder.take(), self.action_id)
        {
            recorder.complete_action(id, ActionOutcome::Cancelled);
        }
    }
}
