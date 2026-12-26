use std::{
    io::{Cursor, Read},
    sync::{
        Arc,
        mpsc::{Receiver, SyncSender},
    },
    time::{Duration, Instant},
};

use sage_acp_core::{
    EgressTransport, FrameWriteOutcome, OutboundFrame, SafeDiagnostic, SafeStderrDiagnostic,
    TreeExit, ZeroProcessToken,
};
use sage_acp_runtime::{
    BlockingStdout, EXIT_OBSERVED, ProcessTreeControl, RunnerProcessControl, RuntimeHost,
    StdinTransport, shared_host::LeaseSlot,
};
use sage_process::error::LaunchError;

use super::host::CodexSharedHost;

pub(super) struct LeasePipes {
    pub(super) stdin: SharedCodexStdin,
    pub(super) stdout: SharedCodexStdout,
    pub(super) control: SharedCodexControl,
}

impl LeasePipes {
    pub(super) fn new(
        slot: LeaseSlot,
        lease_epoch: u64,
        host: Arc<CodexSharedHost>,
        (inbound, outbound): (SyncSender<Vec<u8>>, Receiver<Vec<u8>>),
    ) -> Self {
        Self {
            stdin: SharedCodexStdin {
                slot,
                host: Arc::clone(&host),
                inbound: Some(inbound),
            },
            stdout: SharedCodexStdout {
                rx: Some(outbound),
                pending: Cursor::default(),
            },
            control: SharedCodexControl {
                slot,
                lease_epoch,
                host,
            },
        }
    }
}

pub(super) struct SharedCodexStdin {
    slot: LeaseSlot,
    host: Arc<CodexSharedHost>,
    inbound: Option<SyncSender<Vec<u8>>>,
}

impl EgressTransport for SharedCodexStdin {
    fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        let value = serde_json::from_slice(frame.payload());
        let (Some(inbound), Ok(value)) = (&self.inbound, value) else {
            return FrameWriteOutcome::ZeroByteFailure;
        };
        self.host
            .write_lease_frame(self.slot, value, frame.class(), inbound)
    }
}

impl StdinTransport for SharedCodexStdin {
    fn close(&mut self) {
        if self.inbound.take().is_some() {
            self.host.detach_lease_input(self.slot);
        }
    }
}

pub(super) struct SharedCodexStdout {
    rx: Option<Receiver<Vec<u8>>>,
    pending: Cursor<Vec<u8>>,
}

impl BlockingStdout for SharedCodexStdout {
    fn read_chunk(&mut self, target: &mut [u8]) -> Result<usize, LaunchError> {
        let read = self.pending.read(target).unwrap_or(0);
        if read > 0 || target.is_empty() {
            return Ok(read);
        }
        let next = self.rx.as_ref().and_then(|rx| rx.recv().ok());
        let Some(bytes) = next.filter(|bytes| !bytes.is_empty()) else {
            self.rx = None;
            return Ok(0);
        };
        self.pending = Cursor::new(bytes);
        Ok(self.pending.read(target).unwrap_or(0))
    }
}

#[derive(Clone)]
pub(super) struct SharedCodexControl {
    slot: LeaseSlot,
    lease_epoch: u64,
    host: Arc<CodexSharedHost>,
}

impl ProcessTreeControl for SharedCodexControl {
    type ZeroProof = ZeroProcessToken;

    fn request_termination(&self, reason: TreeExit) -> Result<(), LaunchError> {
        self.host.begin_lease_teardown(self.slot, reason, None)
    }

    fn request_graceful_termination(
        &self,
        reason: TreeExit,
        grace: Duration,
    ) -> Result<(), LaunchError> {
        self.host
            .begin_lease_teardown(self.slot, reason, Some(grace))
    }

    fn observe_root_exit(&self) -> Result<TreeExit, LaunchError> {
        self.host
            .os_control
            .log_wait_handle_observation(EXIT_OBSERVED);
        Ok(self.host.wait_lease_exit(self.slot))
    }

    fn wait_zero(&self) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.wait_zero_before(RuntimeHost::close_deadline())
    }

    fn stderr_watermark(&self) -> Option<u64> {
        self.host.os_control.stderr_watermark()
    }

    fn harness_error(&self, deadline: Instant, watermark: u64) -> Option<String> {
        self.host.os_control.harness_error(deadline, watermark)
    }
}

impl RunnerProcessControl for SharedCodexControl {
    fn wait_zero_before(
        &self,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.host
            .release_and_wait_zero(self.slot, self.lease_epoch, None, deadline)
    }

    fn terminate_zero_before(
        &self,
        reason: TreeExit,
        deadline: Instant,
    ) -> Result<(TreeExit, ZeroProcessToken), LaunchError> {
        self.host
            .release_and_wait_zero(self.slot, self.lease_epoch, Some(reason), deadline)
    }

    fn stderr_summary(&self) -> Result<SafeDiagnostic, LaunchError> {
        self.host.os_control.stderr_summary()
    }

    fn stderr_diagnostic(&self) -> Result<SafeStderrDiagnostic, LaunchError> {
        self.host.os_control.stderr_diagnostic()
    }

    fn native_exit_code_if_exited(&self) -> Result<Option<i32>, LaunchError> {
        self.host.os_control.native_exit_code_if_exited()
    }

    fn exit_before_termination(&self) -> Result<Option<TreeExit>, LaunchError> {
        self.host.os_control.exit_before_termination()
    }
}
