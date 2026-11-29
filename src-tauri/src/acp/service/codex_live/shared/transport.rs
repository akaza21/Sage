use std::sync::Arc;
use std::time::Instant;

use crate::acp::{
    bindings::codex::CodexDiscoveryRunError,
    process::{StdinEndpoint, StdoutEndpoint, TreeExit},
    runtime::{
        ActivationTransport, BlockingStdout, EgressTransport, RunnerControl, StdinTransport,
    },
    service::codex_operation::CodexOperationCancellation,
    transport::{FrameWriteOutcome, OutboundFrame},
};
use sage_process::error::LaunchError;

use super::lease::{SharedCodexStdin, SharedCodexStdout};

pub(in crate::acp::service) enum CodexStdin {
    Direct(StdinEndpoint),
    Shared(SharedCodexStdin),
}

impl CodexStdin {
    pub(in crate::acp::service) fn close(&mut self) {
        match self {
            Self::Direct(stdin) => stdin.close(),
            Self::Shared(stdin) => stdin.close(),
        }
    }
}

impl EgressTransport for CodexStdin {
    fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        match self {
            Self::Direct(stdin) => stdin.write_frame(frame),
            Self::Shared(stdin) => stdin.write_frame(frame),
        }
    }
}

impl StdinTransport for CodexStdin {
    fn close(&mut self) {
        CodexStdin::close(self);
    }
}

impl ActivationTransport for CodexStdin {
    fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        match self {
            Self::Direct(stdin) => stdin.write_frame(frame),
            Self::Shared(stdin) => stdin.write_frame(frame),
        }
    }
}

pub(in crate::acp::service) enum CodexStdout {
    Direct(StdoutEndpoint),
    Shared(SharedCodexStdout),
}

impl BlockingStdout for CodexStdout {
    fn read_chunk(&mut self, target: &mut [u8]) -> Result<usize, LaunchError> {
        match self {
            Self::Direct(stdout) => stdout.read(target),
            Self::Shared(stdout) => stdout.read_chunk(target),
        }
    }
}

pub(in crate::acp::service) struct RunnerCancellation(RunnerControl);

impl RunnerCancellation {
    pub(in crate::acp::service) fn arc(
        control: RunnerControl,
    ) -> Arc<dyn CodexOperationCancellation> {
        Arc::new(Self(control))
    }
}

impl CodexOperationCancellation for RunnerCancellation {
    fn request_parent_shutdown_until(
        &self,
        deadline: Instant,
    ) -> Result<(), CodexDiscoveryRunError> {
        if Instant::now() >= deadline {
            return Err(CodexDiscoveryRunError::Timeout);
        }
        self.0
            .request_termination(TreeExit::ParentShutdown)
            .map_err(|_| CodexDiscoveryRunError::Cleanup)
    }
}
