use sage_core::sync::lock;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use sage_acp_core::{TreeExit, ZeroProcessToken};
use sage_acp_runtime::shared_host::LeaseSlot;
use sage_process::error::LaunchError;

use super::host::CodexSharedHost;

impl CodexSharedHost {
    pub(super) fn begin_lease_teardown(
        &self,
        slot: LeaseSlot,
        reason: TreeExit,
        grace: Option<Duration>,
    ) -> Result<(), LaunchError> {
        let (cleanup, is_last, dead) = self.release_slot_inner(slot, Some(reason));
        self.write_values(cleanup);
        if !is_last && !dead {
            return Ok(());
        }
        self.evict_from_pool();
        self.close_stdin();
        self.request_stop(reason, grace)
    }

    fn request_stop(&self, reason: TreeExit, grace: Option<Duration>) -> Result<(), LaunchError> {
        match grace {
            Some(duration) => self
                .os_control
                .request_graceful_termination(reason, duration),
            None => self.os_control.request_termination(reason),
        }
    }

    pub(super) fn wait_lease_exit(&self, slot: LeaseSlot) -> Result<TreeExit, LaunchError> {
        let mut inner = lock(&self.inner);
        loop {
            if let Some(exit) = inner.os_exit {
                return Ok(exit);
            }
            if let Some(exit) = inner.leases.get(&slot).and_then(|entry| entry.exited) {
                return Ok(exit);
            }
            if !inner.leases.contains_key(&slot) && inner.dead {
                return Ok(inner.os_exit.unwrap_or(TreeExit::ParentShutdown));
            }
            inner = self
                .cv
                .wait(inner)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
    }

    pub(super) fn release_and_wait_zero(
        &self,
        slot: LeaseSlot,
        lease_epoch: u64,
        terminate: Option<TreeExit>,
        grace: Option<Duration>,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        let (cleanup, is_last, dead) =
            self.release_slot_inner(slot, terminate.or(Some(TreeExit::ParentShutdown)));
        self.write_values(cleanup);
        if !is_last && !dead {
            return Ok((
                terminate.unwrap_or(TreeExit::ParentShutdown),
                ZeroProcessToken::shared_lease_detached(lease_epoch),
            ));
        }
        self.evict_from_pool();
        self.close_stdin();
        if let Some(reason) = terminate {
            let _ = self.request_stop(reason, grace);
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
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        inner
            .os_zero_result
            .unwrap_or(Err(LaunchError::Deadline))
            .map(|exit| (exit, ZeroProcessToken::shared_lease_detached(lease_epoch)))
    }

    pub(super) fn release_slot_inner(
        &self,
        slot: LeaseSlot,
        exit: Option<TreeExit>,
    ) -> (Vec<Value>, bool, bool) {
        let mut inner = lock(&self.inner);
        let mut outgoing = Vec::new();
        if let Some(entry) = inner.leases.get_mut(&slot) {
            entry.tx = None;
            if entry.exited.is_none() {
                entry.exited = exit;
            }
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
        let dead = inner.dead;
        self.cv.notify_all();
        (outgoing, is_last, dead)
    }
}
