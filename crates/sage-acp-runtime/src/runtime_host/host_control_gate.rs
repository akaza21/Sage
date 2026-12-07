use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use super::super::types::HostError;
use super::RuntimeHost;

#[derive(Debug, Default)]
pub(super) struct ControlGate {
    state: Mutex<GateState>,
}

#[derive(Debug, Default)]
struct GateState {
    in_flight: usize,
    parking: bool,
}

impl ControlGate {
    fn lock(&self) -> MutexGuard<'_, GateState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(super) struct ControlHold<'a>(&'a ControlGate);

impl Drop for ControlHold<'_> {
    fn drop(&mut self) {
        let mut state = self.0.lock();
        state.in_flight = state.in_flight.saturating_sub(1);
    }
}

pub struct IdleParkClaim(Arc<RuntimeHost>);

impl IdleParkClaim {
    pub fn is_for(&self, host: &Arc<RuntimeHost>) -> bool {
        Arc::ptr_eq(&self.0, host)
    }
}

impl Drop for IdleParkClaim {
    fn drop(&mut self) {
        self.0.controls.lock().parking = false;
    }
}

impl RuntimeHost {
    pub(super) fn hold_control(&self) -> Result<ControlHold<'_>, HostError> {
        let mut state = self.controls.lock();
        if state.parking {
            return Err(HostError::State);
        }
        state.in_flight += 1;
        Ok(ControlHold(&self.controls))
    }

    pub fn controls_settled(&self) -> bool {
        self.controls.lock().in_flight == 0
    }

    pub fn claim_idle_park(self: &Arc<Self>) -> Option<IdleParkClaim> {
        let mut state = self.controls.lock();
        if state.in_flight > 0 || state.parking {
            return None;
        }
        state.parking = true;
        drop(state);
        Some(IdleParkClaim(Arc::clone(self)))
    }
}
