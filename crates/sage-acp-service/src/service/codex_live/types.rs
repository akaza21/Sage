use std::sync::Arc;

use crate::{
    bindings::runtime::NativeRuntime,
    service::{
        HarnessTurnAccess, harness_access::HarnessTurnGrant, load_intent_snapshot,
        session::PreparedActivation,
    },
};
use sage_acp_core::{IntentSnapshot, LaunchRecovery, NativeResourceMapper, ZeroProcessToken};
use sage_acp_protocol::{access_mode::SessionAccessMode, scheduler::RuntimeOwner};
use sage_acp_runtime::{
    ActivationProcessDriver, ActivationRecovery, CoordinatorActivationJournal, HostCloseIntent,
    HostOutcome, LiveRunnerHandle, ProcessOf, ProjectIntentAuthority, RunnerControl, RuntimeHost,
    SessionTreeLease, ZeroProcessProof,
};
use sage_acp_store::{AbortActivationCommand, ActivationAbortCategory, PrepareTurnCommand};
use sage_db::database::Database;

use super::shared::CodexStdin;

pub(super) struct DatabaseAuthority(pub(super) Database, pub(super) Option<HarnessTurnAccess>);

impl DatabaseAuthority {
    fn grant(&self, owner: &RuntimeOwner) -> Option<HarnessTurnGrant> {
        self.1.as_ref()?(owner)
    }
}

impl ProjectIntentAuthority for DatabaseAuthority {
    fn current_snapshot(&self, command: &PrepareTurnCommand) -> Option<IntentSnapshot> {
        load_intent_snapshot(
            &self.0,
            command.owner.project_id.clone(),
            command.project_generation,
            command.owner.chat_id.clone(),
        )
        .ok()
    }

    fn harness_turn_mode(&self, owner: &RuntimeOwner) -> Option<&'static str> {
        self.grant(owner)?.1
    }

    fn access_chosen_since_message(&self, owner: &RuntimeOwner) -> bool {
        self.grant(owner).is_none_or(|grant| grant.2)
    }

    fn harness_turn_access(&self, owner: &RuntimeOwner) -> Option<SessionAccessMode> {
        self.grant(owner).map(|grant| grant.0)
    }
}

#[derive(Clone)]
pub(in crate::service) struct ActivationAbortIntent {
    pub(super) owner: RuntimeOwner,
    pub(super) binding_digest: String,
    pub(super) artifact_digest: String,
    pub(super) category: ActivationAbortCategory,
}

impl ActivationAbortIntent {
    pub(super) fn from_prepared(prepared: &PreparedActivation) -> Self {
        let digest = prepared.intent.binding_digest.iter();
        Self {
            owner: prepared.owner.clone(),
            binding_digest: digest.map(|byte| format!("{byte:02x}")).collect(),
            artifact_digest: prepared.intent.artifact_digest.clone(),
            category: ActivationAbortCategory::AssemblyFailure,
        }
    }

    pub(super) fn after(&self, category: ActivationAbortCategory) -> Self {
        Self {
            category,
            ..self.clone()
        }
    }

    pub(super) fn command(&self) -> AbortActivationCommand {
        AbortActivationCommand {
            owner: self.owner.clone(),
            binding_digest: self.binding_digest.clone(),
            artifact_digest: self.artifact_digest.clone(),
            category: self.category,
            now_millis: sage_core::time::now_millis(),
        }
    }
}

pub(crate) struct AbortedStart {
    pub(super) abort: ActivationAbortIntent,
    pub(super) lease: SessionTreeLease,
}

pub(super) type CodexProcess =
    ProcessOf<NativeRuntime, NativeResourceMapper, CodexStdin, RunnerControl>;
pub(super) type CodexActivationDriver = ActivationProcessDriver<CodexProcess>;

pub(crate) enum Stopped {
    Token(ZeroProcessToken),
    Proof(ZeroProcessProof),
}

impl Stopped {
    pub(super) fn prove(self, owner: &RuntimeOwner) -> Result<ZeroProcessProof, Self> {
        match self {
            Self::Token(token) => ZeroProcessProof::from_supervisor(owner.clone(), &token)
                .map_err(|_| Self::Token(token)),
            Self::Proof(proof) => Ok(proof),
        }
    }
}

pub(crate) struct LiveHostRecovery {
    pub(super) owner: RuntimeOwner,
    pub(super) host: Arc<RuntimeHost>,
    pub(super) phase: LiveHostPhase,
}

impl LiveHostRecovery {
    pub(super) fn is_for(&self, owner: &RuntimeOwner, host: &Arc<RuntimeHost>) -> bool {
        self.owner == *owner && Arc::ptr_eq(&self.host, host)
    }

    pub(super) fn ends_natively(&self) -> bool {
        matches!(self.phase, LiveHostPhase::NativeEnd)
    }

    pub(super) fn is_parked(&self) -> bool {
        matches!(self.phase, LiveHostPhase::ReplacementPark)
    }

    pub(super) fn in_flight(&self) -> bool {
        matches!(self.phase, LiveHostPhase::InFlight)
    }

    /// Stopping and closing the session leave these phases alone.
    pub(super) fn keeps_host(&self) -> bool {
        self.is_parked() || self.ends_natively() || self.in_flight()
    }
}

pub(crate) enum LiveHostPhase {
    InFlight,
    SendEffect,
    CancelEffect,
    ConfigEffect,
    ReplacementPark,
    NativeEnd,
    CloseEffect(HostCloseIntent),
    Closed(HostCloseIntent, HostOutcome, ClosedShutdown),
}

pub(crate) enum ClosedShutdown {
    Host,
    Exited(Option<Stopped>),
}

#[expect(
    clippy::large_enum_variant,
    reason = "short-lived value moved once; boxing would only add an allocation"
)]
pub(crate) enum PendingCodexRecovery {
    Activation(ActivationRecovery),
    Launch(AbortedStart, LaunchRecovery),
    PreRunner(AbortedStart, RunnerControl),
    Abort(AbortedStart, Stopped),
    ActivationCommitted(RuntimeOwner),
    Journal {
        abort: ActivationAbortIntent,
        journal: CoordinatorActivationJournal,
        token: ZeroProcessToken,
        host: Option<Arc<RuntimeHost>>,
    },
    StartupHost(RuntimeOwner, Arc<RuntimeHost>),
    LiveHost(LiveHostRecovery),
    Driver(ActivationAbortIntent, CodexActivationDriver),
    Projection {
        owner: RuntimeOwner,
        lease: SessionTreeLease,
        stopped: Stopped,
        host: Arc<RuntimeHost>,
    },
    Runner(RuntimeOwner, Arc<LiveRunnerHandle>),
    Runtime(RuntimeOwner, Stopped),
}

impl PendingCodexRecovery {
    pub(super) fn live_host(
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
        phase: LiveHostPhase,
    ) -> Self {
        Self::LiveHost(LiveHostRecovery {
            owner: owner.clone(),
            host: Arc::clone(host),
            phase,
        })
    }

    pub(super) fn startup_host(&self) -> Option<&Arc<RuntimeHost>> {
        match self {
            Self::Journal { host, .. } => host.as_ref(),
            Self::StartupHost(_, host) | Self::Projection { host, .. } => Some(host),
            _ => None,
        }
    }

    pub(in crate::service) fn owner(&self) -> &RuntimeOwner {
        match self {
            Self::Activation(recovery) => recovery.owner(),
            Self::Launch(start, _) | Self::PreRunner(start, _) | Self::Abort(start, _) => {
                &start.abort.owner
            }
            Self::Journal { abort, .. } | Self::Driver(abort, _) => &abort.owner,
            Self::LiveHost(recovery) => &recovery.owner,
            Self::ActivationCommitted(owner)
            | Self::StartupHost(owner, _)
            | Self::Projection { owner, .. }
            | Self::Runner(owner, _)
            | Self::Runtime(owner, _) => owner,
        }
    }
}
