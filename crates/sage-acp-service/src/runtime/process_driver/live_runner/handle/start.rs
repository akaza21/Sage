use std::{
    sync::{Arc, Weak, mpsc},
    time::Instant,
};

use crate::runtime::{
    ActivationProcessDriver, ActivationProjectionRecoveryHandoff, ActivationTransport,
    ActivationZeroProcessHandoff, BlockingStdout, CoordinatorActivationJournal,
    ProjectIntentAuthority, RunnerControl, RunnerProcessControl, RuntimeHost,
};
use sage_acp_core::adapter::{HarnessAdapter, ResourceMapper};

use crate::runtime::{
    ActivationStartupStep,
    process_driver::{DriverMailbox, FirstTurnWorkerContext, StdinTransport},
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

#[allow(
    clippy::large_enum_variant,
    reason = "short-lived value moved once; boxing would only add an allocation"
)]
pub(crate) enum ActivationStartFailure<A, R, T, C = RunnerControl>
where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport + ActivationTransport,
    C: RunnerProcessControl,
{
    Teardown {
        handoff: ActivationZeroProcessHandoff<
            A,
            CoordinatorActivationJournal,
            R,
            sage_acp_core::process::ZeroProcessToken,
        >,
        substep: RunnerStartSubstep,
    },
    Projection {
        handoff: ActivationProjectionRecoveryHandoff<
            A,
            CoordinatorActivationJournal,
            R,
            sage_acp_core::process::ZeroProcessToken,
        >,
        substep: RunnerStartSubstep,
    },
    Retained {
        driver: ActivationProcessDriver<A, CoordinatorActivationJournal, R, T, C>,
        substep: RunnerStartSubstep,
    },
    OwnedByRunner {
        substep: RunnerStartSubstep,
    },
}

pub(crate) struct RunInput<
    A,
    R,
    T,
    Auth,
    Out = sage_acp_core::process::StdoutEndpoint,
    C = RunnerControl,
> where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport + ActivationTransport,
    Auth: ProjectIntentAuthority,
    Out: BlockingStdout + Send + 'static,
    C: RunnerProcessControl,
{
    pub context: FirstTurnWorkerContext<Auth>,
    pub stdout: Out,
    pub host: Weak<RuntimeHost>,
    pub mailbox: Arc<DriverMailbox>,
    pub ready: mpsc::SyncSender<Result<(), ActivationStartFailure<A, R, T, C>>>,
    pub cleanup_deadline: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveRunnerExit {
    Shutdown,
    Failed,
}
