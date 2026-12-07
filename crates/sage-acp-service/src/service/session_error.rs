use sage_acp_runtime::SessionCoordinatorError;

use super::CodexLaunchSetupError;

#[derive(Debug, thiserror::Error)]
pub enum CodexSessionError {
    #[error("the exact Codex binding is unavailable")]
    Binding(sage_binding_codex::CodexAdmissionUnavailable),
    #[error("the Codex session intent is stale or foreign")]
    Intent,
    #[error("The pending undo could not be applied; the rewind remains pending.")]
    RewindUnavailable,
    #[error(transparent)]
    Session(#[from] SessionCoordinatorError),
    #[error("Codex runtime capacity is occupied")]
    Capacity,
    #[error("{0}")]
    RepositoryBusy(sage_acp_store::store::repository_pause::RepositoryPause),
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
    pub fn from_launch_preparation(error: sage_acp_core::adapter::AdapterRuntimeError) -> Self {
        use sage_acp_core::adapter::AdapterRuntimeError;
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
