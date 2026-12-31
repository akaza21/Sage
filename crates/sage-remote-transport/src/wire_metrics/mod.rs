//! Structured per-method wire byte/frame/RTT/retransmit metrics (`#1384`).

mod budgets;

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use sage_host_protocol::codec::WireFrameBytes;
use sage_host_protocol::frame::PROTOCOL_VERSION;
use serde::{Deserialize, Serialize};

pub use self::budgets::{
    WireBudgetEvaluation, WireBudgetThresholds, WireJourneyKind, WireJourneyMeasurement,
    WireRouteKind, WireRouteReport, WireRouteStatus, evaluate_wire_budgets,
};
pub use crate::shaped_stream::{ShapedDuplex, ShapedLinkProfile, ShapedStream, shaped_duplex_pair};

const MAX_LATENCY_SAMPLES: usize = 512;
pub const DEFAULT_PHYSICAL_UNAVAILABLE_REASON: &str = "kernel/ssh-compressed counters unavailable";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum PhysicalByteStatus {
    Unavailable { reason: String },
    Measured { tx_bytes: u64, rx_bytes: u64 },
}

impl Default for PhysicalByteStatus {
    fn default() -> Self {
        Self::Unavailable {
            reason: DEFAULT_PHYSICAL_UNAVAILABLE_REASON.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LatencySummary {
    pub count: u64,
    pub min_us: u64,
    pub p50_us: u64,
    pub p95_us: u64,
    pub max_us: u64,
    pub mean_us: u64,
}

#[derive(Debug, Default)]
struct LatencyAccumulator {
    count: u64,
    sum_us: u128,
    min_us: u64,
    max_us: u64,
    samples: Vec<u64>,
    next_slot: usize,
}

impl LatencyAccumulator {
    fn record(&mut self, value_us: u64) {
        if self.count == 0 {
            self.min_us = value_us;
            self.max_us = value_us;
        } else {
            self.min_us = self.min_us.min(value_us);
            self.max_us = self.max_us.max(value_us);
        }
        self.count = self.count.saturating_add(1);
        self.sum_us = self.sum_us.saturating_add(u128::from(value_us));
        if self.samples.len() < MAX_LATENCY_SAMPLES {
            self.samples.push(value_us);
        } else {
            self.samples[self.next_slot] = value_us;
            self.next_slot = (self.next_slot + 1) % MAX_LATENCY_SAMPLES;
        }
    }

    fn summarize(&self) -> LatencySummary {
        if self.count == 0 {
            return LatencySummary::default();
        }
        let mut sorted = self.samples.clone();
        sorted.sort_unstable();
        let mean = u64::try_from(self.sum_us / u128::from(self.count)).unwrap_or(u64::MAX);
        LatencySummary {
            count: self.count,
            min_us: self.min_us,
            p50_us: percentile(&sorted, 50),
            p95_us: percentile(&sorted, 95),
            max_us: self.max_us,
            mean_us: mean,
        }
    }
}

fn percentile(sorted: &[u64], pct: usize) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = (sorted.len().saturating_sub(1) * pct).div_ceil(100);
    sorted[idx.min(sorted.len() - 1)]
}

#[derive(Debug, Default)]
struct MethodRecord {
    calls: u64,
    tx: WireFrameBytes,
    rx: WireFrameBytes,
    retransmits: u64,
    errors: u64,
    queue_wait: LatencyAccumulator,
    service_time: LatencyAccumulator,
    first_result: LatencyAccumulator,
    ack_rtt: LatencyAccumulator,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireBytesSnapshot {
    pub logical: u64,
    pub framed: u64,
    pub parts: u64,
}

impl From<WireFrameBytes> for WireBytesSnapshot {
    fn from(value: WireFrameBytes) -> Self {
        Self {
            logical: value.logical,
            framed: value.framed,
            parts: u64::from(value.parts),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMethodStats {
    pub calls: u64,
    pub tx: WireBytesSnapshot,
    pub rx: WireBytesSnapshot,
    pub retransmits: u64,
    pub errors: u64,
    pub queue_wait_us: LatencySummary,
    pub service_time_us: LatencySummary,
    pub first_result_us: LatencySummary,
    pub ack_rtt_us: LatencySummary,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WireMetricsSnapshot {
    pub protocol_version: u32,
    pub multipart_48k: bool,
    pub tx: WireBytesSnapshot,
    pub rx: WireBytesSnapshot,
    pub retransmits: u64,
    pub physical_bytes: PhysicalByteStatus,
    pub control_queue_wait_us: LatencySummary,
    pub by_method: BTreeMap<String, WireMethodStats>,
    pub by_frame_kind: BTreeMap<String, WireBytesSnapshot>,
}

#[derive(Debug, Default)]
struct MetricsState {
    multipart_48k: bool,
    tx: WireFrameBytes,
    rx: WireFrameBytes,
    retransmits: u64,
    physical_bytes: PhysicalByteStatus,
    control_queue_wait: LatencyAccumulator,
    by_method: BTreeMap<&'static str, MethodRecord>,
    by_frame_kind: BTreeMap<&'static str, WireFrameBytes>,
}

#[derive(Debug, Default)]
pub struct WireMetricsRecorder {
    state: Mutex<MetricsState>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RpcTimingSample {
    pub queue_wait: Duration,
    pub service_time: Option<Duration>,
    pub first_result: Duration,
    pub ack_rtt: Duration,
    pub ok: bool,
}

impl WireMetricsRecorder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_multipart_48k(&self, enabled: bool) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .multipart_48k = enabled;
    }

    pub fn set_physical_bytes(&self, status: PhysicalByteStatus) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .physical_bytes = status;
    }

    pub fn record_tx_frame(
        &self,
        frame_kind: &'static str,
        method: Option<&'static str>,
        bytes: WireFrameBytes,
    ) {
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.tx += bytes;
        *s.by_frame_kind.entry(frame_kind).or_default() += bytes;
        if let Some(method_name) = method {
            s.by_method.entry(method_name).or_default().tx += bytes;
        }
    }

    pub fn record_rx_frame(
        &self,
        frame_kind: &'static str,
        method: Option<&'static str>,
        bytes: WireFrameBytes,
    ) {
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.rx += bytes;
        *s.by_frame_kind.entry(frame_kind).or_default() += bytes;
        if let Some(method_name) = method {
            s.by_method.entry(method_name).or_default().rx += bytes;
        }
    }

    pub fn record_rpc_complete(&self, method: &'static str, sample: RpcTimingSample) {
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = s.by_method.entry(method).or_default();
        entry.calls = entry.calls.saturating_add(1);
        if !sample.ok {
            entry.errors = entry.errors.saturating_add(1);
        }
        entry.queue_wait.record(dur_us(sample.queue_wait));
        if let Some(svc) = sample.service_time {
            entry.service_time.record(dur_us(svc));
        }
        entry.first_result.record(dur_us(sample.first_result));
        entry.ack_rtt.record(dur_us(sample.ack_rtt));
    }

    pub fn record_control_queue_wait(&self, wait: Duration) {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .control_queue_wait
            .record(dur_us(wait));
    }

    pub fn record_retransmit(&self, method: Option<&'static str>) {
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        s.retransmits = s.retransmits.saturating_add(1);
        if let Some(method_name) = method {
            let entry = s.by_method.entry(method_name).or_default();
            entry.retransmits = entry.retransmits.saturating_add(1);
        }
    }

    pub fn snapshot(&self) -> WireMetricsSnapshot {
        let s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let by_method = s
            .by_method
            .iter()
            .map(|(&name, rec)| {
                (
                    name.to_owned(),
                    WireMethodStats {
                        calls: rec.calls,
                        tx: WireBytesSnapshot::from(rec.tx),
                        rx: WireBytesSnapshot::from(rec.rx),
                        retransmits: rec.retransmits,
                        errors: rec.errors,
                        queue_wait_us: rec.queue_wait.summarize(),
                        service_time_us: rec.service_time.summarize(),
                        first_result_us: rec.first_result.summarize(),
                        ack_rtt_us: rec.ack_rtt.summarize(),
                    },
                )
            })
            .collect();
        let by_frame_kind = s
            .by_frame_kind
            .iter()
            .map(|(&name, bytes)| (name.to_owned(), WireBytesSnapshot::from(*bytes)))
            .collect();
        WireMetricsSnapshot {
            protocol_version: PROTOCOL_VERSION,
            multipart_48k: s.multipart_48k,
            tx: WireBytesSnapshot::from(s.tx),
            rx: WireBytesSnapshot::from(s.rx),
            retransmits: s.retransmits,
            physical_bytes: s.physical_bytes.clone(),
            control_queue_wait_us: s.control_queue_wait.summarize(),
            by_method,
            by_frame_kind,
        }
    }

    pub fn reset(&self) {
        let mut s = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let multipart = s.multipart_48k;
        *s = MetricsState {
            multipart_48k: multipart,
            ..MetricsState::default()
        };
    }
}

fn dur_us(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}
