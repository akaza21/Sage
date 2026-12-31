use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::types::{
    ActionKind, ActionOutcome, ActionTraceRecord, HostLocality, PerfTraceError,
    TRACE_REPORT_SCHEMA_VERSION, TraceStage,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StageStats {
    pub stage: TraceStage,
    pub count: u64,
    pub cancelled_count: u64,
    pub p50_us: u64,
    pub p95_us: u64,
    pub max_us: u64,
    pub total_logical_bytes: u64,
    pub total_wire_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KindSummary {
    pub kind: ActionKind,
    pub locality: HostLocality,
    pub total: u64,
    pub completed: u64,
    pub cancelled: u64,
    pub superseded: u64,
    pub errored: u64,
    pub missing_frame: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_frame_p50_us: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_frame_p95_us: Option<u64>,
    pub total_elapsed_p50_us: u64,
    pub total_elapsed_p95_us: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TraceReport {
    pub schema_version: u32,
    pub dropped_actions: u64,
    pub dropped_spans: u64,
    pub action_count: usize,
    pub summaries: Vec<KindSummary>,
    pub stages: Vec<StageStats>,
    pub actions: Vec<ActionTraceRecord>,
}

fn percentile_u64(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = sorted.len().saturating_mul(pct).div_ceil(100);
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

#[derive(Default)]
struct KindBucket {
    total: u64,
    completed: u64,
    cancelled: u64,
    superseded: u64,
    errored: u64,
    missing_frame: u64,
    first_frames: Vec<u64>,
    elapsed: Vec<u64>,
}

#[derive(Default)]
struct StageBucket {
    count: u64,
    cancelled_count: u64,
    durations: Vec<u64>,
    logical_bytes: u64,
    wire_bytes: u64,
}

pub(super) fn build_report(
    mut actions: Vec<ActionTraceRecord>,
    dropped_actions: u64,
    dropped_spans: u64,
) -> TraceReport {
    actions.sort_by_key(|record| record.action_id);

    let mut by_kind: BTreeMap<(ActionKind, HostLocality), KindBucket> = BTreeMap::new();
    let mut by_stage: BTreeMap<TraceStage, StageBucket> = BTreeMap::new();

    for action in &actions {
        let bucket = by_kind.entry((action.kind, action.locality)).or_default();
        bucket.total = bucket.total.saturating_add(1);
        bucket.elapsed.push(action.total_elapsed_us);
        match action.outcome {
            ActionOutcome::Completed => bucket.completed = bucket.completed.saturating_add(1),
            ActionOutcome::Cancelled => bucket.cancelled = bucket.cancelled.saturating_add(1),
            ActionOutcome::Superseded => bucket.superseded = bucket.superseded.saturating_add(1),
            ActionOutcome::Error => bucket.errored = bucket.errored.saturating_add(1),
            ActionOutcome::MissingFrame => {
                bucket.missing_frame = bucket.missing_frame.saturating_add(1);
            }
        }
        if let Some(frame_us) = action.first_frame_us {
            bucket.first_frames.push(frame_us);
        }

        for span in &action.spans {
            let s = by_stage.entry(span.stage).or_default();
            s.count = s.count.saturating_add(1);
            if span.cancelled {
                s.cancelled_count = s.cancelled_count.saturating_add(1);
            }
            s.durations.push(span.elapsed_us);
            s.logical_bytes = s.logical_bytes.saturating_add(span.logical_bytes);
            s.wire_bytes = s.wire_bytes.saturating_add(span.wire_bytes);
        }
    }

    let summaries = by_kind
        .into_iter()
        .map(|((kind, locality), mut b)| {
            b.elapsed.sort_unstable();
            b.first_frames.sort_unstable();
            let (first_frame_p50_us, first_frame_p95_us) = if b.first_frames.is_empty() {
                (None, None)
            } else {
                (
                    Some(percentile_u64(&b.first_frames, 50)),
                    Some(percentile_u64(&b.first_frames, 95)),
                )
            };
            KindSummary {
                kind,
                locality,
                total: b.total,
                completed: b.completed,
                cancelled: b.cancelled,
                superseded: b.superseded,
                errored: b.errored,
                missing_frame: b.missing_frame,
                first_frame_p50_us,
                first_frame_p95_us,
                total_elapsed_p50_us: percentile_u64(&b.elapsed, 50),
                total_elapsed_p95_us: percentile_u64(&b.elapsed, 95),
            }
        })
        .collect();

    let stages = by_stage
        .into_iter()
        .map(|(stage, mut b)| {
            b.durations.sort_unstable();
            let max_us = b.durations.last().copied().unwrap_or(0);
            StageStats {
                stage,
                count: b.count,
                cancelled_count: b.cancelled_count,
                p50_us: percentile_u64(&b.durations, 50),
                p95_us: percentile_u64(&b.durations, 95),
                max_us,
                total_logical_bytes: b.logical_bytes,
                total_wire_bytes: b.wire_bytes,
            }
        })
        .collect();

    let action_count = actions.len();
    TraceReport {
        schema_version: TRACE_REPORT_SCHEMA_VERSION,
        dropped_actions,
        dropped_spans,
        action_count,
        summaries,
        stages,
        actions,
    }
}

pub(super) fn encode_report_json(report: &TraceReport) -> Result<String, PerfTraceError> {
    serde_json::to_string_pretty(report).map_err(PerfTraceError::Serialize)
}

pub(super) fn write_report_json(report: &TraceReport, path: &Path) -> Result<(), PerfTraceError> {
    let encoded = encode_report_json(report)?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(PerfTraceError::Io)?;
    }
    fs::write(path, encoded).map_err(PerfTraceError::Io)
}
