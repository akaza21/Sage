//! Host capability advertisement, OS/arch helpers, shutdown/resource DTOs, and
//! zero-allocation-when-off RPC wire trace span collection (`#1383`, `#1385`, `#1415`, `#1443`).

use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use sage_acp_service::{AcpResourceStats, AcpShutdownReport};
use sage_core::perf_trace::{
    ActionId, MAX_SPANS_PER_ACTION, TraceStage, WireTraceSpan, current_thread_cpu_us,
};
use sage_host_protocol::frame::HostCapabilities;
use sage_host_protocol::id::{RemoteArch, RemoteOsKind};
use sage_workbench_store::WorkbenchShutdownReport;

static ACTIVE_TRACED_RPCS: AtomicUsize = AtomicUsize::new(0);

tokio::task_local! {
    static RPC_TRACE_SPANS: Arc<Mutex<Vec<WireTraceSpan>>>;
}

/// Returns the canonical v3 `HostCapabilities` advertised by `sage-host-runtime`.
pub fn advertised_host_capabilities(tailscale_serve: bool) -> HostCapabilities {
    HostCapabilities {
        worktrees: true,
        port_forward_tunnel: true,
        tailscale_serve,
        frame_parts_48k: true,
        browser_mcp: true,
        prompt_attachment_upload: true,
        agent_login: true,
        artifact_search: true,
        action_trace: true,
        chat_artifact_search: true,
        targeted_thread_queries: true,
        compact_editor_save: true,
        editor_range_save: true,
        chunked_editor_transfer: true,
        conditional_editor_open: true,
        prompt_attachment_batch: true,
        terminal_write_batch: true,
        pull_request_body_preview: true,
    }
}

pub fn current_os_kind() -> RemoteOsKind {
    if cfg!(target_os = "windows") {
        RemoteOsKind::Windows
    } else if cfg!(target_os = "macos") {
        RemoteOsKind::MacOs
    } else {
        RemoteOsKind::Linux
    }
}

pub fn current_arch() -> RemoteArch {
    if cfg!(target_arch = "aarch64") {
        RemoteArch::Aarch64
    } else {
        RemoteArch::X86_64
    }
}

/// Structured outcome of `LocalHostEngine::shutdown_blocking_within` (`#1443`).
#[derive(Debug, Clone, Default)]
pub struct HostShutdownReport {
    pub acp: Option<AcpShutdownReport>,
    pub workbench: Option<WorkbenchShutdownReport>,
    pub timed_out: bool,
}

/// Read-only host resource accounting snapshot for `#1385` soak & churn checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostResourceStats {
    pub acp: AcpResourceStats,
    pub kept_reads_bytes: usize,
    pub kept_reads_entries: usize,
    pub kept_reads_clients: usize,
    pub remote_terminal_streams: u32,
    pub remote_terminal_replay_bytes: usize,
    pub pending_staged_uploads: usize,
    pub ready_staged_uploads: usize,
}

#[inline]
pub(crate) fn is_rpc_tracing_active() -> bool {
    ACTIVE_TRACED_RPCS.load(Ordering::Relaxed) > 0
}

pub(crate) fn record_rpc_span(span: WireTraceSpan) {
    if !is_rpc_tracing_active() {
        return;
    }
    let _ = RPC_TRACE_SPANS.try_with(|spans| {
        let mut guard = spans.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.len() < MAX_SPANS_PER_ACTION {
            guard.push(span);
        }
    });
}

pub(crate) struct RpcStageTimer {
    inner: Option<(TraceStage, Instant, Option<u64>)>,
}

impl RpcStageTimer {
    #[inline]
    pub(crate) fn start(stage: TraceStage) -> Self {
        if !is_rpc_tracing_active() {
            return Self { inner: None };
        }
        Self {
            inner: Some((stage, Instant::now(), current_thread_cpu_us())),
        }
    }

    #[inline]
    pub(crate) fn finish(mut self, logical_bytes: u64) {
        if let Some((stage, started, cpu_start)) = self.inner.take() {
            let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
            let cpu_us = match (cpu_start, current_thread_cpu_us()) {
                (Some(before), Some(after)) => Some(after.saturating_sub(before)),
                _ => None,
            };
            record_rpc_span(WireTraceSpan {
                stage,
                elapsed_us,
                cpu_us,
                logical_bytes,
                wire_bytes: 0,
            });
        }
    }
}

impl Drop for RpcStageTimer {
    fn drop(&mut self) {
        if let Some((stage, started, cpu_start)) = self.inner.take() {
            let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
            let cpu_us = match (cpu_start, current_thread_cpu_us()) {
                (Some(before), Some(after)) => Some(after.saturating_sub(before)),
                _ => None,
            };
            record_rpc_span(WireTraceSpan {
                stage,
                elapsed_us,
                cpu_us,
                logical_bytes: 0,
                wire_bytes: 0,
            });
        }
    }
}

struct ActiveTraceGuard;

impl Drop for ActiveTraceGuard {
    fn drop(&mut self) {
        ACTIVE_TRACED_RPCS.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) async fn scope_rpc_trace<T, Fut, FBytes>(
    action_id: u64,
    fut: Fut,
    measure_logical_bytes: FBytes,
) -> (T, Vec<WireTraceSpan>)
where
    Fut: Future<Output = T>,
    FBytes: FnOnce(&T) -> u64,
{
    ACTIVE_TRACED_RPCS.fetch_add(1, Ordering::AcqRel);
    let _guard = ActiveTraceGuard;
    let spans = Arc::new(Mutex::new(Vec::<WireTraceSpan>::with_capacity(4)));
    let started = Instant::now();
    let cpu_start = current_thread_cpu_us();
    let output = RPC_TRACE_SPANS.scope(Arc::clone(&spans), fut).await;
    let elapsed_us = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    let cpu_us = match (cpu_start, current_thread_cpu_us()) {
        (Some(before), Some(after)) => Some(after.saturating_sub(before)),
        _ => None,
    };
    let logical_bytes = measure_logical_bytes(&output);
    let collected = {
        let mut guard = spans.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.len() < MAX_SPANS_PER_ACTION {
            guard.push(WireTraceSpan {
                stage: TraceStage::HostWorker,
                elapsed_us,
                cpu_us,
                logical_bytes,
                wire_bytes: 0,
            });
        }
        std::mem::take(&mut *guard)
    };
    if sage_core::perf_trace::is_enabled() {
        sage_core::perf_trace::record_wire_spans(Some(ActionId(action_id)), &collected);
    }
    (output, collected)
}
