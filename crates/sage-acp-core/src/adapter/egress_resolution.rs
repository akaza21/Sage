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

impl EgressResolution {
    pub fn is_unsent(self) -> bool {
        matches!(self, Self::QueueRejected | Self::WriteZeroBytes)
    }

    pub fn is_undelivered(self) -> bool {
        self.is_unsent() || self == Self::DeliveryUnknown
    }
}
