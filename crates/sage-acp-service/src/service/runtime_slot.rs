use sage_core::sync::lock;
use std::sync::{Arc, Mutex, MutexGuard};

use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::RuntimeHost;

mod access;
mod recovery;
mod shutdown;
pub(crate) use shutdown::drain_mcp_listeners;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub(super) enum RuntimeSlotError {
    #[error("the one live runtime slot is occupied")]
    Occupied,
    #[error("the live runtime belongs to a different session epoch")]
    Foreign,
    #[error("runtime shutdown has started")]
    Stopping,
    #[error("the exact runtime owner requires authoritative recovery")]
    Recovery,
}

pub(super) enum State {
    Empty,
    Held {
        owner: RuntimeOwner,
        phase: Phase,
    },
    Stopping {
        owner: Option<RuntimeOwner>,
        host: Option<Arc<RuntimeHost>>,
    },
    Stopped,
}

pub(super) enum Phase {
    Starting,
    StartingRecovery,
    Primed(Arc<RuntimeHost>),
    Claimed(Arc<RuntimeHost>),
    Recovery(Arc<RuntimeHost>),
}

impl Phase {
    fn host(&self) -> Option<&Arc<RuntimeHost>> {
        match self {
            Self::Primed(host) | Self::Claimed(host) | Self::Recovery(host) => Some(host),
            Self::Starting | Self::StartingRecovery => None,
        }
    }
}

impl State {
    fn refusal(&self) -> RuntimeSlotError {
        match self {
            Self::Stopping { .. } | Self::Stopped => RuntimeSlotError::Stopping,
            _ => RuntimeSlotError::Foreign,
        }
    }

    fn held(&mut self, owner: &RuntimeOwner) -> Result<&mut Phase, RuntimeSlotError> {
        let refusal = self.refusal();
        match self {
            Self::Held {
                owner: current,
                phase,
            } if *current == *owner => Ok(phase),
            _ => Err(refusal),
        }
    }

    fn vacant(&self) -> Result<(), RuntimeSlotError> {
        match self {
            Self::Empty => Ok(()),
            Self::Held { .. } => Err(RuntimeSlotError::Occupied),
            Self::Stopping { .. } | Self::Stopped => Err(RuntimeSlotError::Stopping),
        }
    }
}

pub(super) struct RuntimeSlot {
    state: Mutex<State>,
    pub config: Arc<sage_acp_core::ConfigChannel>,
    pub commands: Arc<sage_acp_core::CommandChannel>,
    pub mcp: Arc<sage_acp_core::McpChannel>,
    pub goal: Arc<sage_acp_core::GoalChannel>,
    pub usage: Arc<sage_acp_protocol::usage::UsageChannel>,
    pub harness_access: super::harness_access::HarnessAccessSlot,
    pub(super) launched_full_access: std::sync::atomic::AtomicBool,
    pub(super) mcp_listeners: Mutex<Vec<super::host::InstalledMcpListener>>,
}

impl RuntimeSlot {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(State::Empty),
            config: Arc::new(sage_acp_core::ConfigChannel::default()),
            commands: Arc::default(),
            mcp: Arc::default(),
            goal: Arc::new(sage_acp_core::GoalChannel::default()),
            usage: Arc::default(),
            harness_access: Default::default(),
            launched_full_access: std::sync::atomic::AtomicBool::new(false),
            mcp_listeners: Mutex::new(Vec::new()),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn claim(
        &self,
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
    ) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        state.vacant()?;
        let phase = Phase::Claimed(host);
        *state = State::Held { owner, phase };
        Ok(())
    }

    pub(super) fn reserve_start(&self, owner: RuntimeOwner) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        state.vacant()?;
        self.config.reserve(owner.clone());
        self.goal.reserve(owner.clone());
        self.commands.reserve(owner.clone());
        let phase = Phase::Starting;
        *state = State::Held { owner, phase };
        Ok(())
    }

    pub(super) fn finish_start(
        &self,
        owner: &RuntimeOwner,
        host: Arc<RuntimeHost>,
    ) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        let phase = state.held(owner)?;
        match phase {
            Phase::Starting => *phase = Phase::Primed(host),
            Phase::StartingRecovery => return Err(RuntimeSlotError::Recovery),
            _ => return Err(RuntimeSlotError::Foreign),
        }
        Ok(())
    }

    pub(super) fn publish_start(&self, owner: &RuntimeOwner) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        let phase = state.held(owner)?;
        match phase {
            Phase::Primed(host) => *phase = Phase::Claimed(Arc::clone(host)),
            Phase::StartingRecovery | Phase::Recovery(_) => return Err(RuntimeSlotError::Recovery),
            Phase::Starting | Phase::Claimed(_) => return Err(RuntimeSlotError::Foreign),
        }
        self.config.publish(owner);
        self.goal.publish(owner);
        drop(state);
        self.commands.publish(owner);
        Ok(())
    }

    fn vacate(&self, mut state: MutexGuard<'_, State>, owner: &RuntimeOwner) {
        self.clear_channels(owner);
        *state = State::Empty;
    }

    pub(super) fn abandon_start(&self, owner: &RuntimeOwner) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match state.held(owner)? {
            Phase::Starting => self.vacate(state, owner),
            Phase::StartingRecovery => return Err(RuntimeSlotError::Recovery),
            _ => return Err(RuntimeSlotError::Foreign),
        }
        Ok(())
    }

    pub(super) fn abort_start(&self, owner: &RuntimeOwner) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match state.held(owner)? {
            Phase::Starting | Phase::StartingRecovery => self.vacate(state, owner),
            _ => return Err(RuntimeSlotError::Foreign),
        }
        Ok(())
    }

    pub(super) fn abort_claimed_start(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
    ) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        let held = state.held(owner)?.host();
        if !held.is_some_and(|current| Arc::ptr_eq(current, host)) {
            return Err(RuntimeSlotError::Foreign);
        }
        self.vacate(state, owner);
        Ok(())
    }

    pub(super) fn for_owner(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<Arc<RuntimeHost>, RuntimeSlotError> {
        match self.lock().held(owner)? {
            Phase::Claimed(host) => Ok(Arc::clone(host)),
            Phase::Recovery(_) | Phase::StartingRecovery => Err(RuntimeSlotError::Recovery),
            Phase::Starting | Phase::Primed(_) => Err(RuntimeSlotError::Foreign),
        }
    }

    pub(super) fn mark_recovery(&self, owner: &RuntimeOwner) -> Result<(), RuntimeSlotError> {
        self.config.set_hydrating(owner, false);
        let remove_config = || {
            self.config
                .remove(owner)
                .map_err(|_| RuntimeSlotError::Recovery)
        };
        let mut state = self.lock();
        let phase = state.held(owner)?;
        match phase {
            Phase::Starting => {
                self.clear_channels(owner);
                *phase = Phase::StartingRecovery;
            }
            Phase::StartingRecovery => {}
            Phase::Primed(host) | Phase::Claimed(host) => {
                remove_config()?;
                self.clear_reports(owner);
                *phase = Phase::Recovery(Arc::clone(host));
            }
            Phase::Recovery(_) => {
                self.clear_reports(owner);
                remove_config()?;
            }
        }
        Ok(())
    }

    pub(super) fn release(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
    ) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match state.held(owner)? {
            Phase::Claimed(current) if Arc::ptr_eq(current, host) => self.vacate(state, owner),
            Phase::Recovery(_) => return Err(RuntimeSlotError::Recovery),
            _ => return Err(RuntimeSlotError::Foreign),
        }
        Ok(())
    }

    pub(super) fn release_recovered(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
    ) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match state.held(owner)? {
            Phase::Recovery(current) if Arc::ptr_eq(current, host) => self.vacate(state, owner),
            _ => return Err(RuntimeSlotError::Foreign),
        }
        Ok(())
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }
}
