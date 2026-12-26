use super::*;
use sage_core::sync::lock;

impl RuntimeSlot {
    pub(crate) fn install_agents_listener(
        &self,
        handle: crate::delegation::mcp_transport::AgentsMcpStopHandle,
    ) {
        let previous = lock(&self.agents_listener).replace(handle);
        if let Some(previous) = previous {
            previous.stop();
        }
    }

    pub(crate) fn stop_agents_listener(&self) {
        let previous = lock(&self.agents_listener).take();
        if let Some(previous) = previous {
            previous.stop();
        }
    }

    pub(crate) fn begin_shutdown(&self) -> Option<Arc<RuntimeHost>> {
        let mut state = self.lock();
        self.stop_agents_listener();
        self.config.clear_all();
        self.goal.clear_all();
        self.commands.clear_all();
        self.mcp.clear_all();
        self.usage.clear_all();
        self.set_launched_full_access(false);
        let (owner, host) = match &*state {
            State::Empty => (None, None),
            State::Held { owner, phase } => (Some(owner.clone()), phase.host().cloned()),
            State::Stopping { .. } | State::Stopped => return None,
        };
        *state = State::Stopping {
            owner,
            host: host.clone(),
        };
        host
    }

    pub(crate) fn shutdown_failed(&self) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        let State::Stopping {
            owner: Some(owner),
            host: Some(host),
        } = &*state
        else {
            return Err(RuntimeSlotError::Stopping);
        };
        *state = State::Held {
            owner: owner.clone(),
            phase: Phase::Recovery(Arc::clone(host)),
        };
        Ok(())
    }

    pub(crate) fn finish_shutdown(&self) -> Result<(), RuntimeSlotError> {
        let mut state = self.lock();
        if !matches!(&*state, State::Stopping { .. }) {
            return Err(RuntimeSlotError::Recovery);
        }
        *state = State::Stopped;
        Ok(())
    }

    pub(super) fn clear_channels(&self, owner: &RuntimeOwner) {
        self.stop_agents_listener();
        self.config.clear(owner);
        self.clear_reports(owner);
        self.set_launched_full_access(false);
    }

    pub(super) fn clear_reports(&self, owner: &RuntimeOwner) {
        self.goal.clear(owner);
        self.commands.clear(owner);
        self.mcp.clear(owner);
        self.usage.clear(owner);
    }
}

impl Drop for RuntimeSlot {
    fn drop(&mut self) {
        self.stop_agents_listener();
    }
}
