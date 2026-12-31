use std::time::{Duration, Instant};

use super::*;
use crate::service::host::InstalledMcpListener;
use sage_core::sync::lock;

const MAX_SLOT_MCP_LISTENERS: usize = 8;

impl RuntimeSlot {
    pub(crate) fn install_mcp_listener(&self, listener: InstalledMcpListener) {
        let mut listeners = lock(&self.mcp_listeners);
        if listeners.len() >= MAX_SLOT_MCP_LISTENERS
            && let Some(evicted) = listeners.first()
        {
            evicted.stop();
            listeners.remove(0);
        }
        listeners.push(listener);
    }

    pub(crate) fn installed_mcp_listener_count(&self) -> usize {
        lock(&self.mcp_listeners).len()
    }

    pub(crate) fn stop_mcp_listeners(&self) -> Vec<InstalledMcpListener> {
        let listeners = std::mem::take(&mut *lock(&self.mcp_listeners));
        for listener in &listeners {
            listener.stop();
        }
        listeners
    }

    pub(crate) fn begin_shutdown(&self) -> (Option<Arc<RuntimeHost>>, Vec<InstalledMcpListener>) {
        let mut state = self.lock();
        let listeners = self.stop_mcp_listeners();
        self.config.clear_all();
        self.goal.clear_all();
        self.commands.clear_all();
        self.mcp.clear_all();
        self.usage.clear_all();
        self.set_launched_full_access(false);
        let (owner, host) = match &*state {
            State::Empty => (None, None),
            State::Held { owner, phase } => (Some(owner.clone()), phase.host().cloned()),
            State::Stopping { .. } | State::Stopped => return (None, listeners),
        };
        *state = State::Stopping {
            owner,
            host: host.clone(),
        };
        (host, listeners)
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
        let _ = self.stop_mcp_listeners();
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

pub(crate) fn drain_mcp_listeners(listeners: &[InstalledMcpListener], deadline: Instant) -> bool {
    let mut all_drained = true;
    for listener in listeners {
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(500));
        if !listener.wait_stopped(remaining) {
            all_drained = false;
        }
    }
    all_drained
}

impl Drop for RuntimeSlot {
    fn drop(&mut self) {
        let _ = self.stop_mcp_listeners();
    }
}
