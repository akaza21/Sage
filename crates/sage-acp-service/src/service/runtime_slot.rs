use std::sync::{Arc, Mutex};

use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::RuntimeHost;

mod access;
mod recovery;
mod shutdown;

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
    Starting {
        owner: RuntimeOwner,
    },
    StartingRecovery {
        owner: RuntimeOwner,
    },
    Primed {
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
    },
    Claimed {
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
    },
    Recovery {
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
    },
    Stopping {
        owner: Option<RuntimeOwner>,
        host: Option<Arc<RuntimeHost>>,
    },
    Stopped,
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
    pub(super) agents_listener:
        Mutex<Option<crate::delegation::mcp_transport::AgentsMcpStopHandle>>,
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
            agents_listener: Mutex::new(None),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn claim(
        &self,
        owner: RuntimeOwner,
        host: Arc<RuntimeHost>,
    ) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match &*state {
            State::Empty => {
                *state = State::Claimed { owner, host };
                Ok(())
            }
            State::Starting { .. }
            | State::StartingRecovery { .. }
            | State::Primed { .. }
            | State::Claimed { .. }
            | State::Recovery { .. } => Err(RuntimeSlotError::Occupied),
            State::Stopping { .. } | State::Stopped => Err(RuntimeSlotError::Stopping),
        }
    }

    pub(super) fn reserve_start(&self, owner: RuntimeOwner) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match &*state {
            State::Empty => {
                self.config.reserve(owner.clone());
                self.goal.reserve(owner.clone());
                self.commands.reserve(owner.clone());
                *state = State::Starting { owner };
                Ok(())
            }
            State::Starting { .. }
            | State::StartingRecovery { .. }
            | State::Primed { .. }
            | State::Claimed { .. }
            | State::Recovery { .. } => Err(RuntimeSlotError::Occupied),
            State::Stopping { .. } | State::Stopped => Err(RuntimeSlotError::Stopping),
        }
    }

    pub(super) fn finish_start(
        &self,
        owner: &RuntimeOwner,
        host: Arc<RuntimeHost>,
    ) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match &*state {
            State::Starting { owner: current } if current == owner => {
                *state = State::Primed {
                    owner: current.clone(),
                    host,
                };
                Ok(())
            }
            State::StartingRecovery { owner: current } if current == owner => {
                Err(RuntimeSlotError::Recovery)
            }
            State::Stopping { .. } | State::Stopped => Err(RuntimeSlotError::Stopping),
            State::Empty
            | State::Starting { .. }
            | State::StartingRecovery { .. }
            | State::Primed { .. }
            | State::Claimed { .. }
            | State::Recovery { .. } => Err(RuntimeSlotError::Foreign),
        }
    }

    pub(super) fn publish_start(&self, owner: &RuntimeOwner) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match &*state {
            State::Primed {
                owner: current,
                host,
            } if current == owner => {
                *state = State::Claimed {
                    owner: current.clone(),
                    host: Arc::clone(host),
                };
                self.config.publish(owner);
                self.goal.publish(owner);
                drop(state);
                self.commands.publish(owner);
                Ok(())
            }
            State::StartingRecovery { owner: current } | State::Recovery { owner: current, .. }
                if current == owner =>
            {
                Err(RuntimeSlotError::Recovery)
            }
            State::Stopping { .. } | State::Stopped => Err(RuntimeSlotError::Stopping),
            State::Empty
            | State::Starting { .. }
            | State::StartingRecovery { .. }
            | State::Primed { .. }
            | State::Claimed { .. }
            | State::Recovery { .. } => Err(RuntimeSlotError::Foreign),
        }
    }

    pub(super) fn abandon_start(&self, owner: &RuntimeOwner) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match &*state {
            State::Starting { owner: current } if current == owner => {
                self.clear_channels(owner);
                *state = State::Empty;
                Ok(())
            }
            State::StartingRecovery { owner: current } if current == owner => {
                Err(RuntimeSlotError::Recovery)
            }
            State::Stopping { .. } | State::Stopped => Err(RuntimeSlotError::Stopping),
            State::Empty
            | State::Starting { .. }
            | State::StartingRecovery { .. }
            | State::Primed { .. }
            | State::Claimed { .. }
            | State::Recovery { .. } => Err(RuntimeSlotError::Foreign),
        }
    }

    pub(super) fn abort_start(&self, owner: &RuntimeOwner) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match &*state {
            State::Starting { owner: current } | State::StartingRecovery { owner: current }
                if current == owner =>
            {
                self.clear_channels(owner);
                *state = State::Empty;
                Ok(())
            }
            State::Stopping { .. } | State::Stopped => Err(RuntimeSlotError::Stopping),
            State::Empty
            | State::Starting { .. }
            | State::StartingRecovery { .. }
            | State::Primed { .. }
            | State::Claimed { .. }
            | State::Recovery { .. } => Err(RuntimeSlotError::Foreign),
        }
    }

    pub(super) fn abort_claimed_start(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
    ) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match &*state {
            State::Primed {
                owner: current,
                host: current_host,
            }
            | State::Claimed {
                owner: current,
                host: current_host,
            }
            | State::Recovery {
                owner: current,
                host: current_host,
            } if current == owner && Arc::ptr_eq(current_host, host) => {
                self.clear_channels(owner);
                *state = State::Empty;
                Ok(())
            }
            State::Stopping { .. } | State::Stopped => Err(RuntimeSlotError::Stopping),
            State::Empty
            | State::Starting { .. }
            | State::StartingRecovery { .. }
            | State::Primed { .. }
            | State::Claimed { .. }
            | State::Recovery { .. } => Err(RuntimeSlotError::Foreign),
        }
    }

    pub(super) fn for_owner(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<Arc<RuntimeHost>, RuntimeSlotError> {
        match &*self.lock() {
            State::Claimed {
                owner: current,
                host,
            } if current == owner => Ok(Arc::clone(host)),
            State::Recovery { owner: current, .. } if current == owner => {
                Err(RuntimeSlotError::Recovery)
            }
            State::StartingRecovery { owner: current } if current == owner => {
                Err(RuntimeSlotError::Recovery)
            }
            State::Starting { .. }
            | State::StartingRecovery { .. }
            | State::Primed { .. }
            | State::Claimed { .. }
            | State::Recovery { .. }
            | State::Empty => Err(RuntimeSlotError::Foreign),
            State::Stopping { .. } | State::Stopped => Err(RuntimeSlotError::Stopping),
        }
    }

    pub(super) fn mark_recovery(&self, owner: &RuntimeOwner) -> Result<(), RuntimeSlotError> {
        self.config.set_hydrating(owner, false);
        let mut state = self.lock();
        match &*state {
            State::Starting { owner: current } if current == owner => {
                self.clear_channels(owner);
                *state = State::StartingRecovery {
                    owner: current.clone(),
                };
                Ok(())
            }
            State::Primed {
                owner: current,
                host,
            }
            | State::Claimed {
                owner: current,
                host,
            } if current == owner => {
                self.config
                    .remove(owner)
                    .map_err(|_| RuntimeSlotError::Recovery)?;
                self.goal.clear(owner);
                self.commands.clear(owner);
                self.mcp.clear(owner);
                self.usage.clear(owner);
                *state = State::Recovery {
                    owner: current.clone(),
                    host: Arc::clone(host),
                };
                Ok(())
            }
            State::StartingRecovery { owner: current } if current == owner => Ok(()),
            State::Recovery { owner: current, .. } if current == owner => {
                self.goal.clear(owner);
                self.commands.clear(owner);
                self.mcp.clear(owner);
                self.usage.clear(owner);
                self.config
                    .remove(owner)
                    .map_err(|_| RuntimeSlotError::Recovery)
            }
            State::Stopping { .. } | State::Stopped => Err(RuntimeSlotError::Stopping),
            State::Empty
            | State::Starting { .. }
            | State::StartingRecovery { .. }
            | State::Primed { .. }
            | State::Claimed { .. }
            | State::Recovery { .. } => Err(RuntimeSlotError::Foreign),
        }
    }

    pub(super) fn release(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
    ) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match &*state {
            State::Claimed {
                owner: current,
                host: current_host,
            } if current == owner && Arc::ptr_eq(current_host, host) => {
                self.clear_channels(owner);
                *state = State::Empty;
                Ok(())
            }
            State::Recovery { owner: current, .. } if current == owner => {
                Err(RuntimeSlotError::Recovery)
            }
            State::Stopping { .. } | State::Stopped => Err(RuntimeSlotError::Stopping),
            State::Empty
            | State::Starting { .. }
            | State::StartingRecovery { .. }
            | State::Primed { .. }
            | State::Claimed { .. }
            | State::Recovery { .. } => Err(RuntimeSlotError::Foreign),
        }
    }

    pub(super) fn release_recovered(
        &self,
        owner: &RuntimeOwner,
        host: &Arc<RuntimeHost>,
    ) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        match &*state {
            State::Recovery {
                owner: current,
                host: current_host,
            } if current == owner && Arc::ptr_eq(current_host, host) => {
                self.clear_channels(owner);
                *state = State::Empty;
                Ok(())
            }
            State::Stopping { .. } | State::Stopped => Err(RuntimeSlotError::Stopping),
            State::Empty
            | State::Starting { .. }
            | State::StartingRecovery { .. }
            | State::Primed { .. }
            | State::Claimed { .. }
            | State::Recovery { .. } => Err(RuntimeSlotError::Foreign),
        }
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
