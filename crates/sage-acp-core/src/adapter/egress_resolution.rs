use super::EgressResolution;
use crate::transport::FrameWriteOutcome;

impl From<FrameWriteOutcome> for EgressResolution {
    fn from(outcome: FrameWriteOutcome) -> Self {
        match outcome {
            FrameWriteOutcome::Complete => Self::Written,
            FrameWriteOutcome::ZeroByteFailure => Self::WriteZeroBytes,
            FrameWriteOutcome::DeliveryUnknown { .. } => Self::DeliveryUnknown,
        }
    }
}
