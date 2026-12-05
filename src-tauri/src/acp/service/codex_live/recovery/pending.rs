use std::sync::Arc;

use crate::acp::{
    runtime::{
        CoordinatorActivationJournal, LiveRunnerHandle, RunnerControl, RuntimeHost,
        SessionTreeLease,
    },
    store::ActivationAbortCategory,
};
use sage_acp_protocol::scheduler::RuntimeOwner;

use super::super::{ActivationAbortIntent, CodexActivationDriver, live_recovery::LiveHostRecovery};

// Each variant is a unique, non-cloneable recovery authority. Keeping its
// payload inline makes replacement under the single mutex atomic.
#[allow(
    clippy::large_enum_variant,
    reason = "short-lived value moved once; boxing would only add an allocation"
)]
pub(in crate::acp::service) enum PendingCodexRecovery {
    Activation {
        recovery: crate::acp::runtime::ActivationRecovery,
    },
    Launch {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        lease: SessionTreeLease,
        recovery: crate::acp::process::LaunchRecovery,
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
        token: crate::acp::process::ZeroProcessToken,
    },
    Abort {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        lease: SessionTreeLease,
        proof: crate::acp::runtime::ZeroProcessProof,
    },
    ActivationCommitted {
        owner: RuntimeOwner,
    },
    /// The activation journal could not be converted to a narrower lease.
    /// It remains the only authority that can decide whether the durable
    /// session is still activating or has entered the runtime phase.
    Journal {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        journal: CoordinatorActivationJournal,
        proof: crate::acp::process::ZeroProcessToken,
        host: Option<(Arc<RuntimeHost>, bool)>,
    },
    /// A constructed host has closed its mailbox but did not join before the
    /// activation cleanup deadline.  Keep the exact host until the join and
    /// matching slot release both converge.
    StartupHost {
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
        claimed: bool,
    },
    /// A live command reached an effect-unknown outcome.  The slot and this
    /// payload intentionally retain the same host until bounded shutdown (or
    /// the close recovery path) proves it is safe to release capacity.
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
        proof: crate::acp::runtime::ZeroProcessProof,
        host: Arc<RuntimeHost>,
    },
    ProjectionToken {
        owner: RuntimeOwner,
        lease: SessionTreeLease,
        token: crate::acp::process::ZeroProcessToken,
        host: Arc<RuntimeHost>,
    },
    Runner {
        owner: RuntimeOwner,
        runner: Arc<LiveRunnerHandle>,
    },
    RuntimeZeroToken {
        owner: RuntimeOwner,
        token: crate::acp::process::ZeroProcessToken,
    },
    RuntimeProjection {
        owner: RuntimeOwner,
        proof: crate::acp::runtime::ZeroProcessProof,
    },
}

impl PendingCodexRecovery {
    pub(in crate::acp::service) fn owner(&self) -> Option<RuntimeOwner> {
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
