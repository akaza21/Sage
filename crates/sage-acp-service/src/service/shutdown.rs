use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};

use sage_acp_runtime::{BoundedThread, HostError, ThreadWaitError};
use sage_binding_codex::CodexDiscoveryRunError;
use sage_core::sync::lock;

use super::AcpService;

impl AcpService {
    pub fn shutdown_blocking(&self) -> Result<(), HostError> {
        self.delegation.shutdown();
        self.idle_release.stop();
        let deadline = Instant::now() + sage_acp_core::close_budget();
        self.close_agent_tabs_for_shutdown(deadline);
        self.clear_lane_channels();
        let discovery = self.stop_discovery(deadline);
        self.shutdown_codex_recovery(deadline)?;
        self.close_runtimes(deadline)?;
        let notifier = self.stop_notifier(deadline);
        let journal = self.close_journal(deadline);
        let unfinished = self
            .lanes()
            .filter(|lane| lane.runtime.finish_shutdown().is_err())
            .count();
        let lanes = match unfinished {
            0 => Ok(()),
            _ => Err(HostError::RecoveryRequired),
        };
        self.codex_shared_hosts
            .shutdown_all(Instant::now() + sage_acp_core::close_budget());
        discovery.and(notifier).and(journal).and(lanes)
    }

    fn clear_lane_channels(&self) {
        for lane in self.lanes() {
            lane.runtime.config.clear_all();
            lane.runtime.goal.clear_all();
        }
    }

    fn stop_discovery(&self, deadline: Instant) -> Result<(), HostError> {
        let timeout = deadline.saturating_duration_since(Instant::now());
        self.codex_discovery
            .shutdown(timeout)
            .map_err(|error| match error {
                CodexDiscoveryRunError::Timeout => HostError::Deadline,
                CodexDiscoveryRunError::Cleanup => HostError::RecoveryRequired,
                _ => HostError::Unavailable,
            })
    }

    fn close_runtimes(&self, deadline: Instant) -> Result<(), HostError> {
        let runtimes: Vec<_> = self
            .lanes()
            .filter_map(|lane| Some((lane.runtime.begin_shutdown()?, lane)))
            .collect();
        let outcomes =
            sage_acp_core::close_all(&runtimes, |(runtime, _)| runtime.shutdown(deadline));
        let mut closed = Ok(());
        for ((_, lane), outcome) in runtimes.iter().zip(outcomes) {
            if outcome.is_err() {
                let reopened = lane.runtime.shutdown_failed();
                closed = closed
                    .and(outcome)
                    .and(reopened.map_err(|_| HostError::RecoveryRequired));
            }
        }
        closed
    }

    fn stop_notifier(&self, deadline: Instant) -> Result<(), HostError> {
        let Some(notifier) = self.notifier.clone() else {
            return Ok(());
        };
        let timeout = deadline.saturating_duration_since(Instant::now());
        let clean = Arc::new(AtomicBool::new(false));
        let completed = Arc::clone(&clean);
        BoundedThread::spawn("sage-acp-notifier-stop", move || {
            let stopped = sage_core::rt::block_on(notifier.shutdown_with_timeout(timeout));
            completed.store(stopped, Ordering::Release);
        })
        .map_err(|_| HostError::Unavailable)?
        .wait(timeout)
        .map_err(map_thread_wait)?;
        clean
            .load(Ordering::Acquire)
            .then_some(())
            .ok_or(HostError::Deadline)
    }

    fn close_journal(&self, deadline: Instant) -> Result<(), HostError> {
        self.journal.close_when_drained();
        let mut thread = lock(&self.journal_thread);
        if let Some(worker) = thread.as_mut() {
            worker
                .wait(deadline.saturating_duration_since(Instant::now()))
                .map_err(map_thread_wait)
                .inspect_err(|_| self.journal.shutdown())?;
        }
        *thread = None;
        Ok(())
    }
}

impl Drop for AcpService {
    fn drop(&mut self) {
        self.delegation.shutdown();
        self.browser_attachments.retire_all();
        self.clear_lane_channels();
        let deadline = Instant::now() + sage_acp_core::close_budget();
        for _ in 0..2 {
            if Instant::now() >= deadline
                || !self.has_retained_recovery()
                || self.shutdown_codex_recovery(deadline).is_ok()
            {
                break;
            }
        }
        let _ = self.stop_discovery(deadline);
        let _ = self.close_runtimes(deadline);
        let _ = self.stop_notifier(deadline);
        let _ = self.close_journal(deadline);
        for lane in self.lanes() {
            let _ = lane.runtime.finish_shutdown();
        }
        self.codex_shared_hosts.shutdown_all(deadline);
    }
}

fn map_thread_wait(error: ThreadWaitError) -> HostError {
    match error {
        ThreadWaitError::Timeout => HostError::Deadline,
        ThreadWaitError::Panicked => HostError::Unavailable,
    }
}
