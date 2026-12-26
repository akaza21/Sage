use std::sync::PoisonError;
use std::time::{Duration, Instant};

use sage_acp_core::{TreeExit, ZeroProcessToken};
use sage_acp_runtime::shared_host::LeaseSlot;
use sage_core::sync::lock;
use sage_process::error::LaunchError;
use serde_json::json;

use super::host::CodexSharedHost;

impl CodexSharedHost {
    pub(super) fn begin_lease_teardown(
        &self,
        slot: LeaseSlot,
        reason: TreeExit,
        grace: Option<Duration>,
    ) -> Result<(), LaunchError> {
        if !self.release_slot(slot, reason) {
            return Ok(());
        }
        (self.evict)(self);
        self.close_stdin();
        match grace {
            Some(grace) => self.os_control.request_graceful_termination(reason, grace),
            None => self.os_control.request_termination(reason),
        }
    }

    pub(super) fn wait_lease_exit(&self, slot: LeaseSlot) -> TreeExit {
        let mut exit = None;
        let still_runs = |inner: &mut super::host::HostInner| {
            let lease = inner.leases.get(&slot);
            exit = inner.os_exit.or_else(|| lease?.exited);
            exit.is_none()
        };
        drop(
            self.cv
                .wait_while(lock(&self.inner), still_runs)
                .unwrap_or_else(PoisonError::into_inner),
        );
        exit.unwrap_or(TreeExit::ParentShutdown)
    }

    pub(super) fn release_and_wait_zero(
        &self,
        slot: LeaseSlot,
        lease_epoch: u64,
        terminate: Option<TreeExit>,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        let detached = |exit| (exit, ZeroProcessToken::shared_lease_detached(lease_epoch));
        let exit = terminate.unwrap_or(TreeExit::ParentShutdown);
        if !self.release_slot(slot, exit) {
            return Ok(detached(exit));
        }
        (self.evict)(self);
        self.close_stdin();
        if let Some(reason) = terminate {
            let _ = self.os_control.request_termination(reason);
        }
        if let Some(zero) = self.claim_os_zero(deadline) {
            return zero.map(|(exit, token)| {
                let token = ZeroProcessToken::shared_last_lease_zero(lease_epoch, token);
                (exit, token)
            });
        }
        let (inner, _) = self
            .cv
            .wait_timeout_while(
                lock(&self.inner),
                deadline.saturating_duration_since(Instant::now()),
                |inner| inner.os_zero_result.is_none(),
            )
            .unwrap_or_else(PoisonError::into_inner);
        inner
            .os_zero_result
            .unwrap_or(Err(LaunchError::Deadline))
            .map(detached)
    }

    /// True when no lease needs the process any more.
    pub(super) fn release_slot(&self, slot: LeaseSlot, exit: TreeExit) -> bool {
        let mut inner = lock(&self.inner);
        let mut outgoing = Vec::new();
        if let Some(entry) = inner.leases.get_mut(&slot) {
            entry.tx = None;
            entry.exited.get_or_insert(exit);
        }
        if let Ok((threads, replies)) = inner.router.release(slot) {
            for thread in threads {
                if let Ok(id) = inner.router.host_request_id() {
                    outgoing.push(json!({
                        "id": id,
                        "method": "thread/unsubscribe",
                        "params": { "threadId": thread }
                    }));
                }
            }
            outgoing.extend(replies);
        }
        let is_last = inner.router.leases() == 0;
        if is_last {
            inner.poolable = false;
            inner.tearing_down_os = true;
        }
        let unused = is_last || inner.dead;
        self.cv.notify_all();
        drop(inner);
        for value in &outgoing {
            self.write_value(value);
        }
        unused
    }
}
