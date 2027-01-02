//! Black-box contract tests for `sage_core::perf_trace` (`#1383`) and performance budget schemas.
//!
//! Contracts locked in:
//! 1. Disabled tracing records zero actions/spans; enabled tracing enforces bounded ring & span
//!    caps, idempotent single terminal outcomes, and RAII cancellation tracking on dropped guards.
//! 2. Local + remote chat switches with merged `WireTraceSpan`s export deterministic, strictly
//!    redacted JSON reports with exact `first_frame_us` and per-stage summaries.
//! 3. `docs/performance/{budgets,measured-budgets}.json` preserve legacy flat `runtime` budgets
//!    while exposing `#1383`/`#1384`/`#1385` budget sections.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use sage_core::perf_trace::{
    ActionKind, ActionOutcome, ActionTraceRecorder, HostLocality, MAX_IN_FLIGHT_ACTIONS,
    MAX_SPANS_PER_ACTION, SpanRecord, TRACE_REPORT_SCHEMA_VERSION, ThreadCpuMark, TraceReport,
    TraceStage, WireTraceSpan, current_thread_cpu_us,
};

#[test]
fn disabled_gate_and_bounded_lifecycle_guards_hold() {
    let disabled = Arc::new(ActionTraceRecorder::new_disabled(8));
    assert!(!disabled.is_enabled());
    assert!(
        disabled
            .begin_action(ActionKind::ChatSwitch, HostLocality::Local)
            .is_none()
    );
    let inactive = disabled.begin_action_guard(ActionKind::ChatSwitch, HostLocality::Local);
    assert!(inactive.action_id().is_none());
    drop(inactive);
    assert_eq!(disabled.snapshot_report().action_count, 0);

    // Bounded ring eviction, span cap, RAII drop cancellation, and idempotent completion.
    let rec = Arc::new(ActionTraceRecorder::new(4));
    for _ in 0..6 {
        let g = rec.begin_action_guard(ActionKind::ChatSwitch, HostLocality::Local);
        assert!(g.complete_at_first_frame());
    }
    let dropped_guard = rec.begin_action_guard(ActionKind::SyntheticTurn, HostLocality::Remote);
    let dropped_id = dropped_guard.action_id().expect("enabled action id");
    {
        let _cancelled_span = rec.enter_stage(dropped_id, TraceStage::TransportWire);
    }
    drop(dropped_guard);

    let capped_id = rec
        .begin_action(ActionKind::EditorOpen, HostLocality::Local)
        .expect("id");
    for _ in 0..(MAX_SPANS_PER_ACTION + 5) {
        rec.record_span(
            capped_id,
            SpanRecord {
                stage: TraceStage::SqliteRead,
                started_offset_us: 1,
                elapsed_us: 2,
                cpu_us: Some(1),
                logical_bytes: 64,
                wire_bytes: 0,
                cancelled: false,
            },
        );
    }
    assert!(rec.complete_expecting_frame(capped_id));
    assert!(!rec.complete_action(capped_id, ActionOutcome::Error));

    let report = rec.snapshot_report();
    assert_eq!(report.schema_version, TRACE_REPORT_SCHEMA_VERSION);
    assert_eq!(report.action_count, 4);
    assert_eq!(report.dropped_actions, 4);
    assert_eq!(report.dropped_spans, 5);

    let cancelled = report
        .actions
        .iter()
        .find(|a| a.action_id == dropped_id)
        .expect("dropped guard action");
    assert_eq!(cancelled.outcome, ActionOutcome::Cancelled);
    assert!(
        cancelled
            .spans
            .iter()
            .any(|s| s.stage == TraceStage::TransportWire && s.cancelled)
    );

    let missing_frame = report
        .actions
        .iter()
        .find(|a| a.action_id == capped_id)
        .expect("missing frame action");
    assert_eq!(missing_frame.outcome, ActionOutcome::MissingFrame);
    assert_eq!(missing_frame.spans.len(), MAX_SPANS_PER_ACTION);
    assert_eq!(missing_frame.dropped_spans, 5);
}

#[test]
fn in_flight_order_stays_bounded_and_cross_thread_cpu_is_omitted() {
    let rec = Arc::new(ActionTraceRecorder::new(64));

    // Anchor one oldest action while completing > MAX_IN_FLIGHT_ACTIONS * 4 newer actions
    // out-of-order so VecDeque compaction is exercised (prevents unbounded in_flight_order leak).
    let anchor = rec
        .begin_action(ActionKind::StartupBoot, HostLocality::Local)
        .expect("anchor");
    let mut peak_order_len = 0usize;
    for _ in 0..(MAX_IN_FLIGHT_ACTIONS * 4) {
        let id = rec
            .begin_action(ActionKind::ChatSwitch, HostLocality::Local)
            .expect("action");
        assert!(rec.complete_at_first_frame(id));
        peak_order_len = peak_order_len.max(rec.in_flight_order_len());
    }
    assert!(
        peak_order_len <= MAX_IN_FLIGHT_ACTIONS * 2,
        "in_flight_order leaked beyond compaction cap: peak={peak_order_len}"
    );
    assert!(rec.complete_at_first_frame(anchor));
    assert_eq!(rec.in_flight_count(), 0);
    assert_eq!(rec.in_flight_order_len(), 0);

    // Same-thread span attributes CPU time on Unix/Windows; cross-thread migration omits cpu_us.
    let aid = rec
        .begin_action(ActionKind::SyntheticTurn, HostLocality::Remote)
        .expect("action");
    let same_thread_span = rec.enter_stage(aid, TraceStage::Input);
    same_thread_span.finish(64, 0);

    let cross_span = rec.enter_stage(aid, TraceStage::HostWorker);
    let mark = ThreadCpuMark::now();
    let cross_elapsed = std::thread::spawn(move || {
        cross_span.finish(128, 256);
        mark.and_then(ThreadCpuMark::elapsed_us)
    })
    .join()
    .expect("worker thread");
    assert_eq!(
        cross_elapsed, None,
        "cross-thread ThreadCpuMark must return None"
    );
    assert!(rec.complete_at_first_frame(aid));

    let report = rec.snapshot_report();
    let rec_action = report
        .actions
        .iter()
        .find(|a| a.action_id == aid)
        .expect("synthetic turn action");
    let input_span = rec_action
        .spans
        .iter()
        .find(|s| s.stage == TraceStage::Input)
        .expect("input span");
    let worker_span = rec_action
        .spans
        .iter()
        .find(|s| s.stage == TraceStage::HostWorker)
        .expect("host worker span");
    #[cfg(any(unix, windows))]
    assert!(input_span.cpu_us.is_some());
    assert_eq!(
        worker_span.cpu_us, None,
        "migrated span must omit cross-thread cpu_us"
    );
    assert_eq!(worker_span.wire_bytes, 256);
}

#[test]
fn hundred_local_and_remote_switches_export_deterministic_redacted_report() {
    let rec = Arc::new(ActionTraceRecorder::new(512));
    for locality in [HostLocality::Local, HostLocality::Remote] {
        for _ in 0..100 {
            let id = rec
                .begin_action(ActionKind::ChatSwitch, locality)
                .expect("action id");
            let input = rec.enter_stage(id, TraceStage::Input);
            input.finish(128, 0);
            if locality == HostLocality::Remote {
                rec.record_wire_spans(
                    id,
                    &[
                        WireTraceSpan {
                            stage: TraceStage::HostWorker,
                            elapsed_us: 400,
                            cpu_us: Some(250),
                            logical_bytes: 2048,
                            wire_bytes: 2112,
                        },
                        WireTraceSpan {
                            stage: TraceStage::SqliteRead,
                            elapsed_us: 150,
                            cpu_us: Some(120),
                            logical_bytes: 2048,
                            wire_bytes: 0,
                        },
                    ],
                );
            }
            let ui = rec.enter_stage(id, TraceStage::UiApply);
            ui.finish(2048, 0);
            assert!(rec.complete_at_first_frame(id));
        }
    }

    let json = rec.export_json().expect("export json");
    let parsed: TraceReport = serde_json::from_str(&json).expect("valid trace json");
    assert_eq!(parsed.action_count, 200);
    assert_eq!(parsed.summaries.len(), 2);
    for summary in &parsed.summaries {
        assert_eq!(summary.total, 100);
        assert_eq!(summary.completed, 100);
        assert!(summary.first_frame_p50_us.is_some());
        assert!(summary.first_frame_p95_us.is_some());
    }
    assert!(parsed.actions.iter().all(|a| a.first_frame_us.is_some()));
    // Closed-enum redaction: no filesystem paths or hostnames appear anywhere in report JSON.
    for forbidden in ["/home/", "C:\\", "127.0.0.1", "Bearer "] {
        assert!(!json.contains(forbidden), "unexpected token {forbidden}");
    }
    #[cfg(any(unix, windows))]
    assert!(current_thread_cpu_us().is_some());
}

#[test]
fn performance_budget_json_schemas_parse_with_native_wire_and_soak_sections() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let budgets_raw =
        fs::read_to_string(root.join("docs/performance/budgets.json")).expect("read budgets.json");
    let budgets: serde_json::Value =
        serde_json::from_str(&budgets_raw).expect("valid budgets.json");
    assert_eq!(budgets["wire"]["bootstrap500UnchangedMaxBytes"], 1024);
    assert_eq!(budgets["wire"]["maxRedundantBootstrapCalls"], 0);
    assert_eq!(budgets["soak"]["maxSettledLiveByteGrowthPercent"], 5.0);
    assert_eq!(
        budgets["nativeActions"]["disabledMedianOverheadMaxPercent"],
        2.0
    );
    // Flat `runtime` object stays compatible with `sage_test_support::read_runtime_budget_ms`.
    assert!(
        budgets["runtime"]
            .as_object()
            .expect("runtime object")
            .values()
            .all(|v| v.is_number())
    );

    let measured_raw = fs::read_to_string(root.join("docs/performance/measured-budgets.json"))
        .expect("read measured-budgets.json");
    let measured: serde_json::Value =
        serde_json::from_str(&measured_raw).expect("valid measured-budgets.json");
    assert_eq!(measured["nativeGpuiActions"]["trackingIssue"], 1383);
    assert_eq!(
        measured["wireRouteBenchmarks"]["routes"]["directSsh"]["status"],
        "untested"
    );
    assert_eq!(measured["soakMemoryChurn"]["budgets"]["cycles"], 30);
}
