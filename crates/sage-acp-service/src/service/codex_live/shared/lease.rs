use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender};
use std::time::{Duration, Instant};

use serde_json::Value;

use sage_acp_core::{
    process::{TreeExit, ZeroProcessToken},
    redaction::{SafeDiagnostic, SafeStderrDiagnostic},
    transport::{FrameWriteOutcome, OutboundFrame},
};
use sage_acp_runtime::{ProcessTreeControl, RunnerProcessControl, shared_host::LeaseSlot};
use sage_process::error::LaunchError;

use super::host::{AdmittedLease, CodexSharedHost};

pub(super) struct LeasePipes {
    pub(super) stdin: SharedCodexStdin,
    pub(super) stdout: SharedCodexStdout,
    pub(super) control: SharedCodexControl,
}

impl LeasePipes {
    pub(super) fn from_admitted(admitted: AdmittedLease) -> Self {
        Self {
            stdin: SharedCodexStdin::new(admitted.slot, Arc::clone(&admitted.host), admitted.tx),
            stdout: SharedCodexStdout::new(admitted.rx),
            control: SharedCodexControl::new(admitted.slot, admitted.lease_epoch, admitted.host),
        }
    }
}

pub(in crate::service) struct SharedCodexStdin {
    slot: LeaseSlot,
    host: Arc<CodexSharedHost>,
    inbound_tx: Option<SyncSender<Vec<u8>>>,
    closed: bool,
}

impl SharedCodexStdin {
    pub(super) fn new(
        slot: LeaseSlot,
        host: Arc<CodexSharedHost>,
        inbound_tx: SyncSender<Vec<u8>>,
    ) -> Self {
        Self {
            slot,
            host,
            inbound_tx: Some(inbound_tx),
            closed: false,
        }
    }

    pub(super) fn write_frame(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        if self.closed {
            return FrameWriteOutcome::ZeroByteFailure;
        }
        let Some(inbound_tx) = self.inbound_tx.as_ref() else {
            return FrameWriteOutcome::ZeroByteFailure;
        };
        let Ok(value) = serde_json::from_slice::<Value>(frame.payload()) else {
            return FrameWriteOutcome::ZeroByteFailure;
        };
        self.host
            .write_lease_frame(self.slot, value, frame.class(), inbound_tx)
    }

    pub(super) fn close(&mut self) {
        if !self.closed {
            self.closed = true;
            self.inbound_tx.take();
            self.host.detach_lease_input(self.slot);
        }
    }
}

pub(in crate::service) struct SharedCodexStdout {
    rx: Receiver<Vec<u8>>,
    pending: Vec<u8>,
    offset: usize,
    eof: bool,
}

impl SharedCodexStdout {
    pub(super) fn new(rx: Receiver<Vec<u8>>) -> Self {
        Self {
            rx,
            pending: Vec::new(),
            offset: 0,
            eof: false,
        }
    }

    pub(super) fn read_chunk(&mut self, target: &mut [u8]) -> Result<usize, LaunchError> {
        if self.eof || target.is_empty() {
            return Ok(0);
        }
        if self.offset < self.pending.len() {
            return Ok(self.copy_pending(target));
        }
        match self.rx.recv() {
            Ok(bytes) if !bytes.is_empty() => {
                self.pending = bytes;
                self.offset = 0;
                Ok(self.copy_pending(target))
            }
            Ok(_) | Err(_) => {
                self.pending.clear();
                self.offset = 0;
                self.eof = true;
                Ok(0)
            }
        }
    }

    fn copy_pending(&mut self, target: &mut [u8]) -> usize {
        let available = &self.pending[self.offset..];
        let count = available.len().min(target.len());
        target[..count].copy_from_slice(&available[..count]);
        self.offset += count;
        if self.offset >= self.pending.len() {
            self.pending.clear();
            self.offset = 0;
        }
        count
    }
}

#[derive(Clone)]
pub(super) struct SharedCodexControl {
    slot: LeaseSlot,
    lease_epoch: u64,
    host: Arc<CodexSharedHost>,
}

impl SharedCodexControl {
    pub(super) fn new(slot: LeaseSlot, lease_epoch: u64, host: Arc<CodexSharedHost>) -> Self {
        Self {
            slot,
            lease_epoch,
            host,
        }
    }
}

impl ProcessTreeControl for SharedCodexControl {
    type ZeroProof = ZeroProcessToken;

    fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        self.host.begin_lease_teardown(self.slot, reason, None)
    }

    fn request_graceful_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        self.host.begin_lease_teardown(
            self.slot,
            reason,
            Some(sage_acp_core::process::graceful_exit::EXIT_GRACE),
        )
    }

    fn wait_root_exit(&self) -> Result<TreeExit, LaunchError> {
        self.host.wait_lease_exit(self.slot)
    }

    fn log_wait_handle_observation(&self, checkpoint: &'static str) {
        self.host
            .os_control()
            .log_wait_handle_observation(checkpoint);
    }

    fn observe_root_exit(&self) -> Result<TreeExit, LaunchError> {
        self.host.wait_lease_exit(self.slot)
    }

    fn wait_zero(&self) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.host.release_and_wait_zero(
            self.slot,
            self.lease_epoch,
            None,
            None,
            Instant::now() + sage_acp_core::process::graceful_exit::close_budget(),
        )
    }

    fn stderr_watermark(&self) -> Option<u64> {
        self.host.os_control().stderr_watermark()
    }

    fn harness_error(&self, deadline: Instant, watermark: u64) -> Option<String> {
        self.host.os_control().harness_error(deadline, watermark)
    }
}

impl RunnerProcessControl for SharedCodexControl {
    fn wait_zero_before(
        &self,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.host
            .release_and_wait_zero(self.slot, self.lease_epoch, None, None, deadline)
    }

    fn terminate_zero_before(
        &self,
        reason: TreeExit,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.host
            .release_and_wait_zero(self.slot, self.lease_epoch, Some(reason), None, deadline)
    }

    fn stderr_summary(&self) -> Result<SafeDiagnostic, LaunchError> {
        self.host.os_control().stderr_summary()
    }

    fn stderr_diagnostic(&self) -> Result<SafeStderrDiagnostic, LaunchError> {
        self.host.os_control().stderr_diagnostic()
    }

    fn native_exit_code_if_exited(&self) -> Result<Option<i32>, LaunchError> {
        self.host.os_control().native_exit_code_if_exited()
    }

    fn exit_before_termination(&self) -> Result<Option<TreeExit>, LaunchError> {
        self.host.os_control().exit_before_termination()
    }

    fn request_graceful_termination_with_grace(
        &self,
        reason: TreeExit,
        grace: Duration,
    ) -> Result<(), LaunchError> {
        self.host
            .begin_lease_teardown(self.slot, reason, Some(grace))
    }

    #[cfg(any(debug_assertions, feature = "diagnostics"))]
    fn real_tree_control(&self) -> Option<sage_acp_core::process::TreeControl> {
        Some(self.host.os_control().clone())
    }
}
