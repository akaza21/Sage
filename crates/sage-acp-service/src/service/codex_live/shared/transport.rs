use sage_acp_core::EgressTransport;
use sage_acp_core::{FrameWriteOutcome, OutboundFrame, StdinEndpoint, StdoutEndpoint};
use sage_acp_runtime::{BlockingStdout, StdinTransport};
use sage_process::error::LaunchError;

use super::lease::{SharedCodexStdin, SharedCodexStdout};

pub(in crate::service) enum CodexStdin {
    Direct(StdinEndpoint),
    Shared(SharedCodexStdin),
}

impl CodexStdin {
    pub(in crate::service) fn close(&mut self) {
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

pub(crate) enum CodexStdout {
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
