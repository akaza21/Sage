use super::*;

impl RuntimeSlot {
    pub(crate) fn install_agents_listener(
        &self,
        handle: crate::delegation::mcp_transport::AgentsMcpStopHandle,
    ) {
        let prev = self
            .agents_listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .replace(handle);
        if let Some(old) = prev {
            old.stop();
        }
    }

    pub(crate) fn stop_agents_listener(&self) {
        let prev = self
            .agents_listener
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(old) = prev {
            old.stop();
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
        self.launched_full_access
            .store(false, std::sync::atomic::Ordering::Release);
        let retained = match &*state {
            State::Primed { owner, host }
            | State::Claimed { owner, host }
            | State::Recovery { owner, host } => Some((owner.clone(), Some(Arc::clone(host)))),
            State::Starting { owner } | State::StartingRecovery { owner } => {
                Some((owner.clone(), None))
            }
            State::Empty | State::Stopping { .. } | State::Stopped => None,
        };
        if matches!(&*state, State::Empty) {
            *state = State::Stopping {
                owner: None,
                host: None,
            };
        } else if let Some((owner, host)) = &retained {
            *state = State::Stopping {
                owner: Some(owner.clone()),
                host: host.as_ref().map(Arc::clone),
            };
        }
        retained.and_then(|(_, host)| host)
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
        *state = State::Recovery {
            owner: owner.clone(),
            host: Arc::clone(host),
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
        self.goal.clear(owner);
        self.commands.clear(owner);
        self.mcp.clear(owner);
        self.usage.clear(owner);
        self.launched_full_access
            .store(false, std::sync::atomic::Ordering::Release);
    }
}

impl Drop for RuntimeSlot {
    fn drop(&mut self) {
        self.stop_agents_listener();
    }
}
