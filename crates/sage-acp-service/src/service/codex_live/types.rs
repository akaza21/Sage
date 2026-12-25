use std::sync::Arc;

use crate::{
    bindings::runtime::NativeRuntime,
    service::{HarnessTurnAccess, load_intent_snapshot, session::PreparedActivation},
};
use sage_acp_core::{IntentSnapshot, NativeResourceMapper};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::{
    ActivationProcessDriver, CoordinatorActivationJournal, LiveRunnerHandle, ProcessOf,
    ProjectIntentAuthority, RunnerControl, RuntimeHost, SessionTreeLease, ZeroProcessProof,
};
use sage_acp_store::{AbortActivationCommand, ActivationAbortCategory, PrepareTurnCommand};

use super::shared::transport::CodexStdin;

pub(super) struct DatabaseAuthority(
    pub(super) sage_db::database::Database,
    pub(super) Option<HarnessTurnAccess>,
);

impl ProjectIntentAuthority for DatabaseAuthority {
    fn current_snapshot(&self, command: &PrepareTurnCommand) -> Option<IntentSnapshot> {
        load_intent_snapshot(
            &self.0,
            command.project_id.clone(),
            command.project_generation,
            command.chat_id.clone(),
        )
        .ok()
    }

    fn harness_turn_mode(&self, owner: &RuntimeOwner) -> Option<&'static str> {
        self.1.as_ref().and_then(|access| access(owner)?.1)
    }

    fn access_chosen_since_message(&self, owner: &RuntimeOwner) -> bool {
        self.1
            .as_ref()
            .and_then(|access| access(owner))
            .is_none_or(|grant| grant.2)
    }

    fn harness_turn_access(
        &self,
        owner: &RuntimeOwner,
    ) -> Option<sage_acp_protocol::access_mode::SessionAccessMode> {
        self.1
            .as_ref()
            .and_then(|access| access(owner))
            .map(|grant| grant.0)
    }
}

#[derive(Clone)]
pub(in crate::service) struct ActivationAbortIntent {
    pub(super) owner: RuntimeOwner,
    pub(super) binding_digest: String,
    pub(super) artifact_digest: String,
}

impl ActivationAbortIntent {
    pub(super) fn from_prepared(prepared: &PreparedActivation) -> Self {
        Self {
            owner: prepared.owner.clone(),
            binding_digest: hex_digest(&prepared.intent.binding_digest),
            artifact_digest: prepared.intent.artifact_digest.clone(),
        }
    }

    pub(super) fn command(&self, category: ActivationAbortCategory) -> AbortActivationCommand {
        AbortActivationCommand {
            project_id: self.owner.project_id.clone(),
            chat_id: self.owner.chat_id.clone(),
            session_id: self.owner.session_id.clone(),
            runtime_epoch: self.owner.runtime_epoch,
            binding_digest: self.binding_digest.clone(),
            artifact_digest: self.artifact_digest.clone(),
            category,
            now_millis: sage_core::time::now_millis(),
        }
    }
}

pub(super) type CodexProcess =
    ProcessOf<NativeRuntime, NativeResourceMapper, CodexStdin, RunnerControl>;
pub(super) type CodexActivationDriver = ActivationProcessDriver<CodexProcess>;

pub(in crate::service) struct LiveHostRecovery {
    pub(in crate::service) owner: RuntimeOwner,
    pub(in crate::service) host: Arc<RuntimeHost>,
    pub(in crate::service) phase: LiveHostRecoveryPhase,
}

pub(in crate::service) enum LiveHostRecoveryPhase {
    SendEffect,
    CancelEffect,
    ConfigEffect,
    ReplacementPark,
    NativeEnd,
    NativeEndInFlight,
    CloseEffect {
        intent: sage_acp_runtime::HostCloseIntent,
    },
    Closed {
        intent: sage_acp_runtime::HostCloseIntent,
        outcome: sage_acp_runtime::HostOutcome,
        authority: ClosedShutdownAuthority,
    },
}

impl LiveHostRecoveryPhase {
    pub(super) fn ends_natively(&self) -> bool {
        matches!(self, Self::NativeEnd | Self::NativeEndInFlight)
    }

    /// Stopping and closing the session leave these phases alone.
    pub(super) fn keeps_host(&self) -> bool {
        matches!(self, Self::ReplacementPark) || self.ends_natively()
    }
}

pub(in crate::service) enum ClosedShutdownAuthority {
    Host,
    Token(sage_acp_core::ZeroProcessToken),
    Release(Option<ZeroProcessProof>),
}

#[expect(
    clippy::large_enum_variant,
    reason = "short-lived value moved once; boxing would only add an allocation"
)]
pub(crate) enum PendingCodexRecovery {
    Activation {
        recovery: sage_acp_runtime::ActivationRecovery,
    },
    Launch {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        lease: SessionTreeLease,
        recovery: sage_acp_core::LaunchRecovery,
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
        token: sage_acp_core::ZeroProcessToken,
    },
    Abort {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        lease: SessionTreeLease,
        proof: ZeroProcessProof,
    },
    ActivationCommitted {
        owner: RuntimeOwner,
    },
    Journal {
        abort: ActivationAbortIntent,
        category: ActivationAbortCategory,
        journal: CoordinatorActivationJournal,
        proof: sage_acp_core::ZeroProcessToken,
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
        proof: ZeroProcessProof,
        host: Arc<RuntimeHost>,
    },
    ProjectionToken {
        owner: RuntimeOwner,
        lease: SessionTreeLease,
        token: sage_acp_core::ZeroProcessToken,
        host: Arc<RuntimeHost>,
    },
    Runner {
        owner: RuntimeOwner,
        runner: Arc<LiveRunnerHandle>,
    },
    RuntimeZeroToken {
        owner: RuntimeOwner,
        token: sage_acp_core::ZeroProcessToken,
    },
    RuntimeProjection {
        owner: RuntimeOwner,
        proof: ZeroProcessProof,
    },
}

impl PendingCodexRecovery {
    pub(super) fn live_host(
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        phase: LiveHostRecoveryPhase,
    ) -> Self {
        Self::LiveHost(LiveHostRecovery {
            owner: owner.clone(),
            host: Arc::clone(host),
            phase,
        })
    }

    pub(super) fn startup_host(&self) -> Option<&Arc<RuntimeHost>> {
        match self {
            Self::Journal {
                host: Some((host, _)),
                ..
            }
            | Self::StartupHost { host, .. }
            | Self::Projection { host, .. }
            | Self::ProjectionToken { host, .. } => Some(host),
            _ => None,
        }
    }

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

fn hex_digest(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
