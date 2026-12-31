use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::time::Instant;

use super::cpu::duration_us;
use super::types::{
    ActionId, ActionKind, ActionOutcome, ActionTraceRecord, HostLocality, MAX_IN_FLIGHT_ACTIONS,
    MAX_SPANS_PER_ACTION, MAX_TRACE_ACTIONS, SpanRecord, TraceStage,
};

pub(super) struct InFlightAction {
    pub(super) action_id: ActionId,
    pub(super) kind: ActionKind,
    pub(super) locality: HostLocality,
    pub(super) started_at: Instant,
    pub(super) started_offset_us: u64,
    pub(super) cpu_start_us: Option<u64>,
    pub(super) first_frame_us: Option<u64>,
    pub(super) logical_bytes: u64,
    pub(super) wire_bytes: u64,
    pub(super) dropped_spans: u64,
    pub(super) spans: Vec<SpanRecord>,
}

pub(super) struct GuardSpanInput {
    pub(super) action_id: ActionId,
    pub(super) stage: TraceStage,
    pub(super) started_at: Instant,
    pub(super) cpu_start_us: Option<u64>,
    pub(super) logical_bytes: u64,
    pub(super) wire_bytes: u64,
    pub(super) cancelled: bool,
}

pub(super) struct RecorderState {
    pub(super) epoch: Instant,
    pub(super) max_actions: usize,
    pub(super) output_path: Option<PathBuf>,
    pub(super) in_flight_order: VecDeque<ActionId>,
    pub(super) in_flight: HashMap<ActionId, InFlightAction>,
    pub(super) completed: VecDeque<ActionTraceRecord>,
    pub(super) dropped_actions: u64,
    pub(super) dropped_spans: u64,
}

impl RecorderState {
    pub(super) fn new(max_actions: usize) -> Self {
        Self {
            epoch: Instant::now(),
            max_actions: max_actions.clamp(1, MAX_TRACE_ACTIONS),
            output_path: None,
            in_flight_order: VecDeque::new(),
            in_flight: HashMap::new(),
            completed: VecDeque::new(),
            dropped_actions: 0,
            dropped_spans: 0,
        }
    }

    pub(super) fn push_completed(&mut self, record: ActionTraceRecord) {
        while self.completed.len() >= self.max_actions {
            self.completed.pop_front();
            self.dropped_actions = self.dropped_actions.saturating_add(1);
        }
        self.completed.push_back(record);
    }

    pub(super) fn evict_excess_in_flight(&mut self, now: Instant) {
        while self.in_flight.len() >= MAX_IN_FLIGHT_ACTIONS {
            let Some(stale_id) = self.in_flight_order.pop_front() else {
                break;
            };
            if let Some(stale) = self.in_flight.remove(&stale_id) {
                let record = finalize_in_flight(stale, ActionOutcome::MissingFrame, now, None);
                self.push_completed(record);
            }
        }
    }

    pub(super) fn push_span(&mut self, action_id: ActionId, span: SpanRecord) {
        let Some(entry) = self.in_flight.get_mut(&action_id) else {
            return;
        };
        entry.logical_bytes = entry.logical_bytes.saturating_add(span.logical_bytes);
        entry.wire_bytes = entry.wire_bytes.saturating_add(span.wire_bytes);
        if entry.spans.len() < MAX_SPANS_PER_ACTION {
            entry.spans.push(span);
        } else {
            entry.dropped_spans = entry.dropped_spans.saturating_add(1);
            self.dropped_spans = self.dropped_spans.saturating_add(1);
        }
    }
}

pub(super) fn finalize_in_flight(
    entry: InFlightAction,
    outcome: ActionOutcome,
    now: Instant,
    cpu_end_us: Option<u64>,
) -> ActionTraceRecord {
    let total_elapsed_us = duration_us(now.saturating_duration_since(entry.started_at));
    let total_cpu_us = match (entry.cpu_start_us, cpu_end_us) {
        (Some(start), Some(end)) => Some(end.saturating_sub(start)),
        _ => None,
    };
    ActionTraceRecord {
        action_id: entry.action_id,
        kind: entry.kind,
        locality: entry.locality,
        outcome,
        started_offset_us: entry.started_offset_us,
        total_elapsed_us,
        total_cpu_us,
        first_frame_us: entry.first_frame_us,
        logical_bytes: entry.logical_bytes,
        wire_bytes: entry.wire_bytes,
        dropped_spans: entry.dropped_spans,
        spans: entry.spans,
    }
}
