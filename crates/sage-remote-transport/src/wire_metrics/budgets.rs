//! Wire benchmark journey definitions and `docs/performance/budgets.json` evaluator (`#1384`).

use serde::{Deserialize, Serialize};

use super::WireMetricsSnapshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireRouteKind {
    LocalIpc,
    SshSimulated,
    TailscaleSimulated,
    DirectSsh,
    TailscaleSsh,
    TailscaleServeWss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireRouteStatus {
    Measured,
    Untested,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireJourneyKind {
    Bootstrap,
    DirtyThread,
    LargeEdit,
    Attachment,
    ArtifactSelection,
    PastedInput,
    Cancel,
    Reconnect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireJourneyMeasurement {
    pub journey: WireJourneyKind,
    pub rpc_count: u64,
    pub ack_rounds: u64,
    pub resync_count: u64,
    pub trailing_rpcs_after_cancel: u64,
    pub metrics: WireMetricsSnapshot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireRouteReport {
    pub route: WireRouteKind,
    pub status: WireRouteStatus,
    pub rtt_ms: u64,
    pub bandwidth_mbps: u64,
    pub multipart_48k: bool,
    pub bootstrap_500_unchanged_rx_bytes: Option<u64>,
    pub redundant_bootstrap_calls: u64,
    pub journeys: Vec<WireJourneyMeasurement>,
}

impl WireRouteReport {
    pub fn untested(route: WireRouteKind) -> Self {
        Self {
            route,
            status: WireRouteStatus::Untested,
            rtt_ms: 0,
            bandwidth_mbps: 0,
            multipart_48k: false,
            bootstrap_500_unchanged_rx_bytes: None,
            redundant_bootstrap_calls: 0,
            journeys: Vec::new(),
        }
    }
}

/// Mirrors `docs/performance/budgets.json` `wire` ceilings for deterministic contract checks (`#1384`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireBudgetThresholds {
    pub bootstrap_500_unchanged_max_bytes: u64,
    pub max_redundant_bootstrap_calls: u64,
    pub bootstrap_warm_unchanged_rpcs: u64,
    pub dirty_thread_refresh_rpcs: u64,
    pub large_edit_save_rpcs: u64,
    pub attachment_stage_1mib_ack_rounds: u64,
    pub artifact_selection_overview_rpcs: u64,
    pub artifact_selection_overview_max_bytes: u64,
    pub pasted_input_64kib_ack_rounds: u64,
    pub cancel_in_flight_max_trailing_rpcs: u64,
    pub reconnect_clean_replay_resyncs: u64,
    pub control_queue_wait_under_load_p95_ms: u64,
}

impl Default for WireBudgetThresholds {
    fn default() -> Self {
        Self {
            bootstrap_500_unchanged_max_bytes: 1024,
            max_redundant_bootstrap_calls: 0,
            bootstrap_warm_unchanged_rpcs: 1,
            dirty_thread_refresh_rpcs: 2,
            large_edit_save_rpcs: 2,
            attachment_stage_1mib_ack_rounds: 3,
            artifact_selection_overview_rpcs: 1,
            artifact_selection_overview_max_bytes: 102_400,
            pasted_input_64kib_ack_rounds: 2,
            cancel_in_flight_max_trailing_rpcs: 0,
            reconnect_clean_replay_resyncs: 0,
            control_queue_wait_under_load_p95_ms: 50,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireBudgetEvaluation {
    pub passed: bool,
    pub violations: Vec<String>,
}

pub fn evaluate_wire_budgets(
    report: &WireRouteReport,
    thresholds: &WireBudgetThresholds,
) -> WireBudgetEvaluation {
    if report.status == WireRouteStatus::Untested {
        return WireBudgetEvaluation {
            passed: true,
            violations: Vec::new(),
        };
    }
    let mut violations = Vec::new();
    if let Some(rx) = report.bootstrap_500_unchanged_rx_bytes
        && rx > thresholds.bootstrap_500_unchanged_max_bytes
    {
        violations.push(format!(
            "bootstrap 500 unchanged RX {rx} B exceeds cap {} B",
            thresholds.bootstrap_500_unchanged_max_bytes
        ));
    }
    if report.redundant_bootstrap_calls > thresholds.max_redundant_bootstrap_calls {
        violations.push(format!(
            "redundant bootstrap calls {} exceeds cap {}",
            report.redundant_bootstrap_calls, thresholds.max_redundant_bootstrap_calls
        ));
    }
    for j in &report.journeys {
        check_journey(j, thresholds, &mut violations);
    }
    WireBudgetEvaluation {
        passed: violations.is_empty(),
        violations,
    }
}

fn check_journey(
    j: &WireJourneyMeasurement,
    thresholds: &WireBudgetThresholds,
    violations: &mut Vec<String>,
) {
    let p95_ms = j.metrics.control_queue_wait_us.p95_us / 1000;
    if p95_ms > thresholds.control_queue_wait_under_load_p95_ms {
        violations.push(format!(
            "{:?} control queue p95 {p95_ms} ms exceeds cap {} ms",
            j.journey, thresholds.control_queue_wait_under_load_p95_ms
        ));
    }
    match j.journey {
        WireJourneyKind::Bootstrap if j.rpc_count > thresholds.bootstrap_warm_unchanged_rpcs => {
            violations.push(format!(
                "bootstrap rpc_count {} > {}",
                j.rpc_count, thresholds.bootstrap_warm_unchanged_rpcs
            ));
        }
        WireJourneyKind::DirtyThread if j.rpc_count > thresholds.dirty_thread_refresh_rpcs => {
            violations.push(format!(
                "dirty_thread rpc_count {} > {}",
                j.rpc_count, thresholds.dirty_thread_refresh_rpcs
            ));
        }
        WireJourneyKind::LargeEdit if j.rpc_count > thresholds.large_edit_save_rpcs => {
            violations.push(format!(
                "large_edit rpc_count {} > {}",
                j.rpc_count, thresholds.large_edit_save_rpcs
            ));
        }
        WireJourneyKind::Attachment
            if j.ack_rounds > thresholds.attachment_stage_1mib_ack_rounds =>
        {
            violations.push(format!(
                "attachment ack_rounds {} > {}",
                j.ack_rounds, thresholds.attachment_stage_1mib_ack_rounds
            ));
        }
        WireJourneyKind::ArtifactSelection => {
            if j.rpc_count > thresholds.artifact_selection_overview_rpcs {
                violations.push(format!(
                    "artifact_selection rpc_count {} > {}",
                    j.rpc_count, thresholds.artifact_selection_overview_rpcs
                ));
            }
            if j.metrics.rx.framed > thresholds.artifact_selection_overview_max_bytes {
                violations.push(format!(
                    "artifact_selection rx {} B > {} B",
                    j.metrics.rx.framed, thresholds.artifact_selection_overview_max_bytes
                ));
            }
        }
        WireJourneyKind::PastedInput if j.ack_rounds > thresholds.pasted_input_64kib_ack_rounds => {
            violations.push(format!(
                "pasted_input ack_rounds {} > {}",
                j.ack_rounds, thresholds.pasted_input_64kib_ack_rounds
            ));
        }
        WireJourneyKind::Cancel
            if j.trailing_rpcs_after_cancel > thresholds.cancel_in_flight_max_trailing_rpcs =>
        {
            violations.push(format!(
                "cancel trailing_rpcs {} > {}",
                j.trailing_rpcs_after_cancel, thresholds.cancel_in_flight_max_trailing_rpcs
            ));
        }
        WireJourneyKind::Reconnect
            if j.resync_count > thresholds.reconnect_clean_replay_resyncs =>
        {
            violations.push(format!(
                "reconnect resync_count {} > {}",
                j.resync_count, thresholds.reconnect_clean_replay_resyncs
            ));
        }
        _ => {}
    }
}
