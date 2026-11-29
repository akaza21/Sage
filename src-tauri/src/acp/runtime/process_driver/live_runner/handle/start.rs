use std::{
    sync::{Arc, Weak, mpsc},
    time::Instant,
};

use crate::acp::{
    bindings::adapter::{HarnessAdapter, ResourceMapper},
    runtime::{
        ActivationProcessDriver, ActivationProjectionRecoveryHandoff, ActivationTransport,
        ActivationZeroProcessHandoff, BlockingStdout, CoordinatorActivationJournal, HostError,
        ProjectIntentAuthority, RunnerControl, RunnerProcessControl, RuntimeHost,
    },
};

use crate::acp::runtime::{
    ActivationStartupStep,
    process_driver::{DriverMailbox, FirstTurnWorkerContext, StdinTransport},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RunnerStartSubstep {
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

// Recovery variants deliberately retain their unique driver/handoff by value;
// callers must consume exactly one authority instead of sharing indirection.
#[allow(clippy::large_enum_variant)]
#[expect(
    dead_code,
    reason = "callers consume the retained authority; nothing reads the cause yet"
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
            crate::acp::process::ZeroProcessToken,
        >,
        error: HostError,
        substep: RunnerStartSubstep,
    },
    Projection {
        handoff: ActivationProjectionRecoveryHandoff<
            A,
            CoordinatorActivationJournal,
            R,
            crate::acp::process::ZeroProcessToken,
        >,
        error: HostError,
        substep: RunnerStartSubstep,
    },
    Retained {
        driver: ActivationProcessDriver<A, CoordinatorActivationJournal, R, T, C>,
        error: HostError,
        substep: RunnerStartSubstep,
    },
    OwnedByRunner {
        error: HostError,
        substep: RunnerStartSubstep,
    },
}

pub(crate) struct RunInput<
    A,
    R,
    T,
    Auth,
    Out = crate::acp::process::StdoutEndpoint,
    C = RunnerControl,
> where
    A: HarnessAdapter,
    R: ResourceMapper,
    T: StdinTransport + ActivationTransport,
    Auth: ProjectIntentAuthority,
    Out: BlockingStdout + Send + 'static,
    C: RunnerProcessControl,
{
    pub(crate) context: FirstTurnWorkerContext<Auth>,
    pub(crate) stdout: Out,
    pub(crate) host: Weak<RuntimeHost>,
    pub(crate) mailbox: Arc<DriverMailbox>,
    pub(crate) ready: mpsc::SyncSender<Result<(), ActivationStartFailure<A, R, T, C>>>,
    pub(crate) cleanup_deadline: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LiveRunnerExit {
    Shutdown,
    Failed,
}
