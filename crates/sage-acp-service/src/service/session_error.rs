use sage_acp_runtime::SessionCoordinatorError;

use super::CodexLaunchSetupError;

#[derive(Debug, thiserror::Error)]
pub enum CodexSessionError {
    #[error("the exact Codex binding is unavailable")]
    Binding(super::CodexAdmissionRefusal),
    #[error("the Codex session intent is stale or foreign")]
    Intent,
    #[error("the session was used with agent version {used}, but {installed} is installed")]
    OlderAgent { used: String, installed: String },
    #[error("the session belongs to another copy or config directory of its agent")]
    OtherAgentCopy,
    #[error("the session's model is no longer offered")]
    ModelGone,
    #[error("The pending undo could not be applied; the rewind remains pending.")]
    RewindUnavailable,
    #[error(transparent)]
    Session(#[from] SessionCoordinatorError),
    #[error("Codex runtime capacity is occupied")]
    Capacity,
    #[error("{0}")]
    RepositoryBusy(sage_acp_store::RepositoryPause),
    #[error("runtime capacity is occupied while an idle runtime answers a session control")]
    CapacityAnswering,
    #[error("the harness requires sign-in before it can continue")]
    SignInRequired,
    #[error("{0}")]
    PromptRefused(&'static str),
    #[error("Codex live runtime requires recovery")]
    Recovery,
    #[error("the session failed while sending; the prompt may have been delivered")]
    DeliveryUnknown,
    #[error("the Steer acknowledgement timed out; the message may have been delivered")]
    SteerOutcomeUnknown,
    #[error("Codex process launch failed: {0:?}")]
    LaunchFailure(sage_process::error::LaunchError),
    #[error("Codex process launch setup failed: {0:?}")]
    LaunchSetup(CodexLaunchSetupError),
    #[error("the agent ended while it started ({setup:?}): {said}")]
    AgentEnded {
        setup: CodexLaunchSetupError,
        said: String,
    },
}

impl CodexSessionError {
    pub fn from_launch_preparation(error: sage_acp_core::AdapterRuntimeError) -> Self {
        use sage_acp_core::AdapterRuntimeError;
        match error {
            AdapterRuntimeError::SignInRequired => Self::SignInRequired,
            AdapterRuntimeError::RewindUnavailable => Self::RewindUnavailable,
            AdapterRuntimeError::ApprovalBridgeUnavailable => {
                Self::LaunchSetup(CodexLaunchSetupError::RunnerStartApprovalBridge)
            }
            _ => Self::LaunchSetup(CodexLaunchSetupError::RuntimeConstruction),
        }
    }

    pub(super) fn quoting(self, said: Option<String>) -> Self {
        match (self, said) {
            (Self::LaunchSetup(setup), Some(said))
                if setup != CodexLaunchSetupError::RunnerStartSessionNotFound =>
            {
                Self::AgentEnded { setup, said }
            }
            (error, _) => error,
        }
    }

    /// True only when cold session activation failed specifically because the harness reported
    /// the requested session/thread was not found or had no rollout (`P2-6`).
    pub fn is_session_resume_failure(&self) -> bool {
        matches!(
            self,
            Self::LaunchSetup(CodexLaunchSetupError::RunnerStartSessionNotFound)
        )
    }
}

#[derive(Debug)]
pub enum SessionDispatchError {
    Binding,
    Operation(CodexSessionError),
}
