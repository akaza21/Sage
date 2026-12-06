use std::sync::Arc;

use crate::{
    runtime::{
        CoordinatorActivationJournal, LiveRunnerHandle, RunnerControl, RuntimeHost,
        SessionTreeLease,
    },
    store::ActivationAbortCategory,
};
use sage_acp_protocol::scheduler::RuntimeOwner;

use super::super::{ActivationAbortIntent, CodexActivationDriver, live_recovery::LiveHostRecovery};

#[allow(
    clippy::large_enum_variant,
    reason = "short-lived value moved once; boxing would only add an allocation"
)]
pub(crate) enum PendingCodexRecovery {
    Activation {
        recovery: crate::runtime::ActivationRecovery,
    },
    Launch {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        lease: SessionTreeLease,
        recovery: crate::process::LaunchRecovery,
    },
    PreRunner {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        lease: SessionTreeLease,
        control: RunnerControl,
    },
    ZeroToken {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        lease: SessionTreeLease,
        token: crate::process::ZeroProcessToken,
    },
    Abort {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        lease: SessionTreeLease,
        proof: crate::runtime::ZeroProcessProof,
    },
    ActivationCommitted {
        owner: RuntimeOwner,
    },
    Journal {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        journal: CoordinatorActivationJournal,
        proof: crate::process::ZeroProcessToken,
        host: Option<(Arc<RuntimeHost>, bool)>,
    },
    StartupHost {
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
        claimed: bool,
    },
    LiveHost(LiveHostRecovery),
    LiveHostInFlight {
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
    },
    Driver {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        driver: CodexActivationDriver,
    },
    Projection {
        owner: RuntimeOwner,
        lease: SessionTreeLease,
        proof: crate::runtime::ZeroProcessProof,
        host: Arc<RuntimeHost>,
    },
    ProjectionToken {
        owner: RuntimeOwner,
        lease: SessionTreeLease,
        token: crate::process::ZeroProcessToken,
        host: Arc<RuntimeHost>,
    },
    Runner {
        owner: RuntimeOwner,
        runner: Arc<LiveRunnerHandle>,
    },
    RuntimeZeroToken {
        owner: RuntimeOwner,
        token: crate::process::ZeroProcessToken,
    },
    RuntimeProjection {
        owner: RuntimeOwner,
        proof: crate::runtime::ZeroProcessProof,
    },
}

impl PendingCodexRecovery {
    pub(in crate::service) fn owner(&self) -> Option<RuntimeOwner> {
        match self {
            Self::Activation { recovery } => Some(recovery.owner().clone()),
            Self::Launch { abort, .. }
            | Self::PreRunner { abort, .. }
            | Self::ZeroToken { abort, .. }
            | Self::Abort { abort, .. }
            | Self::Journal { abort, .. }
            | Self::Driver { abort, .. } => Some(abort.owner.clone()),
            Self::LiveHost(recovery) => Some(recovery.owner.clone()),
            Self::ActivationCommitted { owner }
            | Self::StartupHost { owner, .. }
            | Self::LiveHostInFlight { owner, .. }
            | Self::Projection { owner, .. }
            | Self::ProjectionToken { owner, .. }
            | Self::Runner { owner, .. }
            | Self::RuntimeZeroToken { owner, .. }
            | Self::RuntimeProjection { owner, .. } => Some(owner.clone()),
        }
    }
}
