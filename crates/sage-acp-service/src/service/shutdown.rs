use sage_core::sync::lock;
use std::time::{Duration, Instant};

use super::runtime_slot::drain_mcp_listeners;
use super::*;

/// Structured outcome of a bounded `AcpService` shutdown drain (`#1443`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AcpShutdownReport {
    pub lanes_stopped: usize,
    pub lanes_failed: usize,
    pub mcp_listeners_stopped: usize,
    pub mcp_listeners_drained: bool,
    pub background_terminals_stopped: usize,
    pub terminal_sessions_closed: bool,
    pub probes_cancelled: bool,
    pub journal_drained: bool,
    pub elapsed_ms: u64,
}

impl AcpService {
    pub fn shutdown_blocking(&self) -> Result<(), sage_acp_runtime::HostError> {
        self.shutdown_blocking_within(sage_acp_core::close_budget())
            .map(|_| ())
    }

    /// Deterministically drains delegation, idle sweeps, probe pools, native background
    /// terminals, live lanes, MCP TCP listeners/connections, attached terminal sessions,
    /// projection notifier, journal, and shared hosts within `budget` without early-returning
    /// and stranding downstream subsystems (`#1443`).
    pub fn shutdown_blocking_within(
        &self,
        budget: Duration,
    ) -> Result<AcpShutdownReport, sage_acp_runtime::HostError> {
        let started = Instant::now();
        let deadline = started + budget;
        self.delegation.shutdown();
        self.idle_release.stop();
        self.quota_probes.shutdown();
        self.registry.shutdown_probes();
        *lock(&self.quota_changed) = None;

        let background_terminals_stopped = self.stop_all_background_terminals();
        self.close_agent_tabs_for_shutdown(deadline);
        self.clear_lane_channels();

        let mut failure = None;
        if let Err(error) = self
            .codex_discovery
            .shutdown(deadline.saturating_duration_since(Instant::now()))
        {
            failure.get_or_insert(map_discovery_shutdown(error));
        }
        self.codex_auth.invalidate();
        if let Err(error) = self.shutdown_codex_recovery(deadline) {
            failure.get_or_insert(error);
        }

        let mut stopped_listeners = Vec::new();
        let mut runtimes = Vec::new();
        for lane in self.lanes() {
            let (runtime, listeners) = lane.runtime.begin_shutdown();
            stopped_listeners.extend(listeners);
            if let Some(runtime) = runtime {
                runtimes.push((lane, runtime));
            }
        }
        let outcomes =
            sage_acp_core::close_all(&runtimes, |(_, runtime)| runtime.shutdown(deadline));
        let mut lanes_stopped = 0usize;
        let mut lanes_failed = 0usize;
        let mut runtime_failure = None;
        let mut slot_failure = None;
        for ((lane, _), outcome) in runtimes.iter().zip(outcomes) {
            match outcome {
                Ok(()) => lanes_stopped += 1,
                Err(error) => {
                    lanes_failed += 1;
                    if lane.runtime.shutdown_failed().is_err() {
                        slot_failure = Some(sage_acp_runtime::HostError::RecoveryRequired);
                    }
                    runtime_failure.get_or_insert(error);
                }
            }
        }
        if let Some(error) = slot_failure.or(runtime_failure) {
            failure.get_or_insert(error);
        }

        let mcp_listeners_stopped = stopped_listeners.len();
        let mcp_listeners_drained = drain_mcp_listeners(&stopped_listeners, deadline);
        let terminal_sessions_closed = self.shutdown_terminal_port();

        let remaining = deadline.saturating_duration_since(Instant::now());
        if let Err(error) = self.stop_notifier(remaining) {
            failure.get_or_insert(error);
        }
        self.journal.close_when_drained();
        let journal_drained =
            match self.wait_journal(deadline.saturating_duration_since(Instant::now())) {
                Ok(()) => true,
                Err(error) => {
                    self.journal.shutdown();
                    failure.get_or_insert(error);
                    false
                }
            };
        let mut unfinished = 0usize;
        for lane in self.lanes() {
            if lane.runtime.finish_shutdown().is_err() && !lane.runtime.is_stopped() {
                unfinished += 1;
            }
        }
        if unfinished != 0 {
            failure.get_or_insert(sage_acp_runtime::HostError::RecoveryRequired);
        }
        self.codex_shared_hosts.shutdown_all(deadline);

        let report = AcpShutdownReport {
            lanes_stopped,
            lanes_failed,
            mcp_listeners_stopped,
            mcp_listeners_drained,
            background_terminals_stopped,
            terminal_sessions_closed,
            probes_cancelled: true,
            journal_drained,
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        };
        match failure {
            Some(error) => Err(error),
            None => Ok(report),
        }
    }

    fn clear_lane_channels(&self) {
        for lane in self.lanes() {
            lane.runtime.config.clear_all();
            lane.runtime.goal.clear_all();
        }
    }

    fn stop_notifier(&self, timeout: Duration) -> Result<(), sage_acp_runtime::HostError> {
        let Some(notifier) = self.notifier.as_ref().map(Arc::clone) else {
            return Ok(());
        };
        let clean = Arc::new(AtomicBool::new(false));
        let completed = Arc::clone(&clean);
        let mut thread = BoundedThread::spawn("sage-acp-notifier-stop", move || {
            let stopped = sage_core::rt::block_on(notifier.shutdown_with_timeout(timeout));
            completed.store(stopped, Ordering::Release);
        })
        .map_err(|_| sage_acp_runtime::HostError::Unavailable)?;
        thread.wait(timeout).map_err(map_thread_wait)?;
        if clean.load(Ordering::Acquire) {
            Ok(())
        } else {
            Err(sage_acp_runtime::HostError::Deadline)
        }
    }

    fn wait_journal(&self, timeout: Duration) -> Result<(), sage_acp_runtime::HostError> {
        let mut thread = lock(&self.journal_thread);
        let Some(worker) = thread.as_mut() else {
            return Ok(());
        };
        match worker.wait(timeout) {
            Ok(()) => {
                *thread = None;
                Ok(())
            }
            Err(error) => Err(map_thread_wait(error)),
        }
    }
}

impl Drop for AcpService {
    fn drop(&mut self) {
        self.delegation.shutdown();
        self.idle_release.stop();
        self.quota_probes.shutdown();
        self.registry.shutdown_probes();
        *lock(&self.quota_changed) = None;
        let _ = self.stop_all_background_terminals();
        self.browser_attachments.retire_all();
        self.clear_lane_channels();
        let started = Instant::now();
        let budget = sage_acp_core::close_budget();
        let recovery_deadline = started + budget;
        let mut recovery_attempts = 0_u8;
        while recovery_attempts < 2
            && Instant::now() < recovery_deadline
            && self.has_retained_recovery()
            && self.shutdown_codex_recovery(recovery_deadline).is_err()
        {
            recovery_attempts += 1;
        }
        #[cfg(test)]
        DROP_RECOVERY_ATTEMPTS.fetch_add(usize::from(recovery_attempts), Ordering::AcqRel);
        let _ = self
            .codex_discovery
            .shutdown(budget.saturating_sub(started.elapsed()));
        self.codex_auth.invalidate();
        let mut runtime_stopped = vec![true; self.lanes.len()];
        let mut stopped_listeners = Vec::new();
        let mut runtimes = Vec::new();
        for (index, lane) in self.lanes().enumerate() {
            let (runtime, listeners) = lane.runtime.begin_shutdown();
            stopped_listeners.extend(listeners);
            if let Some(runtime) = runtime {
                runtimes.push((index, lane, runtime));
            }
        }
        let outcomes = sage_acp_core::close_all(&runtimes, |(_, _, runtime)| {
            runtime.shutdown(started + budget)
        });
        for ((index, lane, _), outcome) in runtimes.iter().zip(outcomes) {
            if outcome.is_err() {
                let _ = lane.runtime.shutdown_failed();
                runtime_stopped[*index] = false;
            }
        }
        let _ = drain_mcp_listeners(&stopped_listeners, started + budget);
        let _ = self.shutdown_terminal_port();
        let _ = self.stop_notifier(budget.saturating_sub(started.elapsed()));
        self.journal.close_when_drained();
        if self
            .wait_journal(budget.saturating_sub(started.elapsed()))
            .is_err()
        {
            self.journal.shutdown();
        }
        for (index, lane) in self.lanes().enumerate() {
            if runtime_stopped[index] {
                let _ = lane.runtime.finish_shutdown();
            }
        }
        self.codex_shared_hosts.shutdown_all(started + budget);
    }
}

#[cfg(test)]
pub(super) static DROP_RECOVERY_ATTEMPTS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

fn map_thread_wait(error: ThreadWaitError) -> sage_acp_runtime::HostError {
    match error {
        ThreadWaitError::Timeout => sage_acp_runtime::HostError::Deadline,
        ThreadWaitError::Panicked => sage_acp_runtime::HostError::Unavailable,
    }
}

fn map_discovery_shutdown(
    error: sage_binding_codex::CodexDiscoveryRunError,
) -> sage_acp_runtime::HostError {
    match error {
        sage_binding_codex::CodexDiscoveryRunError::Timeout => {
            sage_acp_runtime::HostError::Deadline
        }
        sage_binding_codex::CodexDiscoveryRunError::Cleanup => {
            sage_acp_runtime::HostError::RecoveryRequired
        }
        _ => sage_acp_runtime::HostError::Unavailable,
    }
}
