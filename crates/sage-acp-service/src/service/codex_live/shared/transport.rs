use sage_acp_core::{EgressTransport, FrameWriteOutcome, OutboundFrame};
use sage_acp_runtime::{BlockingStdout, StdinTransport};
use sage_process::error::LaunchError;

pub(in crate::service) struct CodexStdin(pub(super) Box<dyn StdinTransport>);

impl EgressTransport for CodexStdin {
    fn write(&mut self, frame: &OutboundFrame) -> FrameWriteOutcome {
        self.0.write(frame)
    }
}

impl StdinTransport for CodexStdin {
    fn close(&mut self) {
        self.0.close();
    }
}

pub(crate) struct CodexStdout(pub(super) Box<dyn BlockingStdout + Send>);

impl BlockingStdout for CodexStdout {
    fn read_chunk(&mut self, target: &mut [u8]) -> Result<usize, LaunchError> {
        self.0.read_chunk(target)
    }
}
