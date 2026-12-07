use sage_acp_core::adapter::AdapterRuntimeError;

use super::batch_journal::PumpJournalError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NonfatalRefusal {
    #[error("the harness rejected the session configuration mutation")]
    ConfigMutation,
    #[error("the harness rejected the native Goal mutation")]
    GoalMutation,
    #[error("the harness requires sign-in before it can continue")]
    SignIn,
}

impl NonfatalRefusal {
    pub fn from_adapter(error: &AdapterRuntimeError) -> Option<Self> {
        match error {
            AdapterRuntimeError::ConfigMutationRejected => Some(Self::ConfigMutation),
            AdapterRuntimeError::GoalMutationRejected => Some(Self::GoalMutation),
            AdapterRuntimeError::SignInRequired => Some(Self::SignIn),
            _ => None,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AdapterPumpError {
    #[error("adapter event or command has stale or foreign intent")]
    Intent,
    #[error("there is no exact active Turn for cancellation")]
    NoActiveTurn,
    #[error("adapter runtime is tearing down fail closed")]
    TeardownRequired,
    #[error("adapter batch exceeds a frozen count or actual-byte limit")]
    BatchCapacity,
    #[error("adapter egress is backpressured at its bounded capacity")]
    Backpressure,
    #[error("durable adapter journal failed")]
    Journal(#[from] PumpJournalError),
    #[error("projection ownership changed; authoritative bootstrap is required")]
    BootstrapRequired,
    #[error("projection delivery failed; authoritative recovery is required")]
    RecoveryRequired,
    #[error("{0}")]
    Frame(#[from] sage_acp_core::transport::FrameFailure),
    #[error(transparent)]
    Refused(#[from] NonfatalRefusal),
    #[error(transparent)]
    Adapter(#[from] AdapterRuntimeError),
}
