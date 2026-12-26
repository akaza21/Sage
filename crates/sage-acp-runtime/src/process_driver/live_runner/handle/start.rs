use std::{
    sync::{Arc, Weak, mpsc},
    time::Instant,
};

use crate::{
    ActivationProcessDriver, ActivationZeroProcessHandoff, BlockingStdout, ProjectIntentAuthority,
    RunnerProcessControl, RuntimeHost,
};

use crate::{
    ActivationStartupStep,
    process_driver::{DriverMailbox, FirstTurnWorkerContext, HarnessProcess},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerStartSubstep {
    Spawn,
    StdoutReader,
    ProcessExitWatcher,
    Initialize,
    ApprovalBridge,
    SessionNew,
    SessionResume,
    SessionLoad,
    SessionNotFound,
    SignInRequired,
    ActivationCommit,
    ReadyHandoff,
    Timeout,
    Unexpected,
}

impl From<ActivationStartupStep> for RunnerStartSubstep {
    fn from(value: ActivationStartupStep) -> Self {
        match value {
            ActivationStartupStep::Initialize => Self::Initialize,
            ActivationStartupStep::ApprovalBridge => Self::ApprovalBridge,
            ActivationStartupStep::SessionNew => Self::SessionNew,
            ActivationStartupStep::SessionResume => Self::SessionResume,
            ActivationStartupStep::SessionLoad => Self::SessionLoad,
            ActivationStartupStep::ActivationCommit => Self::ActivationCommit,
            ActivationStartupStep::ReadyHandoff => Self::ReadyHandoff,
        }
    }
}

#[expect(
    clippy::large_enum_variant,
    reason = "short-lived value moved once; boxing would only add an allocation"
)]
pub enum ActivationStartFailure<H: HarnessProcess<Tree: RunnerProcessControl>> {
    Teardown {
        handoff: ActivationZeroProcessHandoff<H>,
        substep: RunnerStartSubstep,
    },
    Projection {
        handoff: ActivationZeroProcessHandoff<H>,
        substep: RunnerStartSubstep,
    },
    Retained {
        driver: ActivationProcessDriver<H>,
        substep: RunnerStartSubstep,
    },
    OwnedByRunner {
        substep: RunnerStartSubstep,
    },
}

impl<H: HarnessProcess<Tree: RunnerProcessControl>> ActivationStartFailure<H> {
    /// Stops the agent process and hands back whatever is left of it.
    pub(crate) fn stopping(
        mut driver: ActivationProcessDriver<H>,
        substep: RunnerStartSubstep,
        deadline: Instant,
    ) -> Self {
        driver.fail_before_runner();
        match driver.take_zero_process_handoff_before(deadline) {
            Ok(handoff) => Self::Teardown { handoff, substep },
            Err(failure) => {
                tracing::warn!(
                    activation_checkpoint = "live_runner.startup.recover",
                    teardown_error = ?failure.error,
                    ?substep,
                    "ACP startup recovery retained driver after teardown wait failed"
                );
                Self::Retained {
                    driver: failure.driver,
                    substep,
                }
            }
        }
    }
}

pub(crate) struct RunInput<
    H: HarnessProcess<Tree: RunnerProcessControl>,
    Auth: ProjectIntentAuthority,
    Out: BlockingStdout + Send + 'static = sage_acp_core::StdoutEndpoint,
> {
    pub context: FirstTurnWorkerContext<Auth>,
    pub stdout: Out,
    pub host: Weak<RuntimeHost>,
    pub mailbox: Arc<DriverMailbox>,
    pub ready: mpsc::SyncSender<Result<(), ActivationStartFailure<H>>>,
    pub cleanup_deadline: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveRunnerExit {
    Shutdown,
    Failed,
}
