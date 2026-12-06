use crate::runtime::SessionCoordinatorError;

use super::CodexLaunchSetupError;

#[derive(Debug, thiserror::Error)]
pub enum CodexSessionError {
    #[error("the exact Codex binding is unavailable")]
    Binding(crate::bindings::codex::CodexAdmissionUnavailable),
    #[error("the Codex session intent is stale or foreign")]
    Intent,
    #[error("The pending undo could not be applied; the rewind remains pending.")]
    RewindUnavailable,
    #[error(transparent)]
    Session(#[from] SessionCoordinatorError),
    #[error("Codex runtime capacity is occupied")]
    Capacity,
    #[error("{0}")]
    RepositoryBusy(crate::store::repository_pause::RepositoryPause),
    #[error("runtime capacity is occupied while an idle runtime answers a session control")]
    CapacityAnswering,
    #[error("the harness requires sign-in before it can continue")]
    SignInRequired,
    #[error("{0}")]
    PromptRefused(&'static str),
    #[error("Codex live runtime requires recovery")]
    Recovery,
    #[error("the Steer acknowledgement timed out; the message may have been delivered")]
    SteerOutcomeUnknown,
    #[error("Codex process launch failed: {0:?}")]
    LaunchFailure(sage_process::error::LaunchError),
    #[error("Codex process launch setup failed: {0:?}")]
    LaunchSetup(CodexLaunchSetupError),
}

impl CodexSessionError {
    pub fn from_launch_preparation(error: crate::bindings::adapter::AdapterRuntimeError) -> Self {
        use crate::bindings::adapter::AdapterRuntimeError;
        match error {
            AdapterRuntimeError::SignInRequired => Self::SignInRequired,
            AdapterRuntimeError::RewindUnavailable => Self::RewindUnavailable,
            AdapterRuntimeError::ApprovalBridgeUnavailable => {
                Self::LaunchSetup(CodexLaunchSetupError::RunnerStartApprovalBridge)
            }
            _ => Self::LaunchSetup(CodexLaunchSetupError::RuntimeConstruction),
        }
    }
}

pub enum SessionDispatchError {
    Binding,
    Operation(CodexSessionError),
}
