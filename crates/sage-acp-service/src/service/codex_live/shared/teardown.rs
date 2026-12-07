use std::time::{Duration, Instant};

use serde_json::{Value, json};

use sage_acp_core::process::{TreeExit, ZeroProcessToken};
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
        match grace {
            Some(duration) => self
                .os_control
                .request_graceful_termination(reason, duration),
            None => self.os_control.request_termination(reason),
        }
    }

    pub(super) fn wait_lease_exit(&self, slot: LeaseSlot) -> Result<TreeExit, LaunchError> {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
            let _ = match grace {
                Some(duration) => self
                    .os_control
                    .request_graceful_termination(reason, duration),
                None => self.os_control.request_termination(reason),
            };
        }
        let claim_winner = {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if !inner.os_zero_claimed {
                inner.os_zero_claimed = true;
                true
            } else {
                false
            }
        };
        if claim_winner {
            let os_res = self.os_control.wait_zero_before(deadline);
            self.join_io_threads();
            let cached = os_res.as_ref().map(|(exit, _)| *exit).map_err(|e| *e);
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            inner.os_zero_result = Some(cached);
            self.cv.notify_all();
            drop(inner);
            os_res.map(|(exit, token)| {
                (
                    exit,
                    ZeroProcessToken::shared_last_lease_zero(lease_epoch, token),
                )
            })
        } else {
            let mut inner = self
                .inner
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while inner.os_zero_result.is_none() {
                let now = Instant::now();
                if now >= deadline {
                    return Err(LaunchError::Deadline);
                }
                let (guard, _) = self
                    .cv
                    .wait_timeout(inner, deadline.saturating_duration_since(now))
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                inner = guard;
            }
            match inner.os_zero_result.unwrap() {
                Ok(exit) => Ok((exit, ZeroProcessToken::shared_lease_detached(lease_epoch))),
                Err(error) => Err(error),
            }
        }
    }

    pub(super) fn release_slot_inner(
        &self,
        slot: LeaseSlot,
        exit: Option<TreeExit>,
    ) -> (Vec<Value>, bool, bool) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
