use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use sage_acp_core::TreeExit;
use sage_acp_protocol::contract::RuntimeEpoch;
use sage_acp_runtime::RunnerControl;
use sage_binding_codex::CodexDiscoveryRunError;

const LIVE_OPERATIONS: usize = super::LIVE_RUNTIME_LANES;

mod admission;
mod invalidation;
use admission::{AdmissionLease, AdmissionState};

fn stop_until(control: &RunnerControl, deadline: Instant) -> Result<(), CodexDiscoveryRunError> {
    if Instant::now() >= deadline {
        return Err(CodexDiscoveryRunError::Timeout);
    }
    control
        .request_termination(TreeExit::ParentShutdown)
        .map_err(|_| CodexDiscoveryRunError::Cleanup)
}

pub(super) struct PreparedCodexOperation {
    invalidation_epoch: u64,
    class: OperationClass,
    cancelled: Arc<AtomicBool>,
    _admission: AdmissionLease,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OperationClass {
    Ephemeral,
    Live,
}

type Settlement = Arc<Mutex<Option<Result<(), CodexDiscoveryRunError>>>>;

struct OperationSlot {
    id: u64,
    class: OperationClass,
    settlement: Settlement,
    cancel_requested: bool,
    cancelled: Arc<AtomicBool>,
    cancellation: Option<RunnerControl>,
}

#[derive(Default)]
struct ActiveState {
    next_id: u64,
    running: Vec<OperationSlot>,
}

impl ActiveState {
    fn count(&self, class: OperationClass) -> usize {
        self.running
            .iter()
            .filter(|slot| slot.class == class)
            .count()
    }

    fn slot_mut(&mut self, id: u64) -> Option<&mut OperationSlot> {
        self.running.iter_mut().find(|slot| slot.id == id)
    }
}

pub(super) struct ActiveCodexOperation {
    gate: Arc<CodexOperationGate>,
    id: u64,
    settled: bool,
}

impl ActiveCodexOperation {
    pub(super) fn register_control(
        &self,
        cancellation: RunnerControl,
    ) -> Result<(), CodexDiscoveryRunError> {
        let mut active = self
            .gate
            .active
            .lock()
            .map_err(|_| CodexDiscoveryRunError::Cleanup)?;
        let slot = active
            .slot_mut(self.id)
            .filter(|slot| slot.cancellation.is_none())
            .ok_or(CodexDiscoveryRunError::Cleanup)?;
        slot.cancellation = Some(cancellation);
        if slot.cancelled.load(Ordering::Acquire) {
            Err(CodexDiscoveryRunError::Timeout)
        } else if slot.cancel_requested || self.gate.shutting_down.load(Ordering::Acquire) {
            Err(CodexDiscoveryRunError::Drift)
        } else {
            Ok(())
        }
    }

    pub(super) fn settle_run<T>(self, result: &Result<T, CodexDiscoveryRunError>) {
        self.settle(match result {
            Err(CodexDiscoveryRunError::Cleanup) => Err(CodexDiscoveryRunError::Cleanup),
            _ => Ok(()),
        });
    }

    pub(super) fn settle(mut self, settlement: Result<(), CodexDiscoveryRunError>) {
        self.gate.finish_active(self.id, settlement);
        self.settled = true;
    }
}

impl Drop for ActiveCodexOperation {
    fn drop(&mut self) {
        if !self.settled {
            self.gate
                .finish_active(self.id, Err(CodexDiscoveryRunError::Cleanup));
        }
    }
}

pub(super) struct CodexOperationGate {
    admission: Arc<Mutex<AdmissionState>>,
    next_runtime_epoch: AtomicU64,
    invalidation_epoch: AtomicU64,
    shutting_down: AtomicBool,
    active: Mutex<ActiveState>,
    active_changed: Condvar,
}

impl CodexOperationGate {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            admission: Arc::new(Mutex::new(AdmissionState::default())),
            next_runtime_epoch: AtomicU64::new(1),
            invalidation_epoch: AtomicU64::new(1),
            shutting_down: AtomicBool::new(false),
            active: Mutex::new(ActiveState::default()),
            active_changed: Condvar::new(),
        })
    }

    pub(super) fn prepare(&self) -> Result<PreparedCodexOperation, CodexDiscoveryRunError> {
        self.prepare_class(OperationClass::Ephemeral)
    }

    pub(super) fn prepare_live(&self) -> Result<PreparedCodexOperation, CodexDiscoveryRunError> {
        self.prepare_class(OperationClass::Live)
    }

    fn prepare_class(
        &self,
        class: OperationClass,
    ) -> Result<PreparedCodexOperation, CodexDiscoveryRunError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(CodexDiscoveryRunError::Unavailable);
        }
        {
            let mut admission = self
                .admission
                .lock()
                .map_err(|_| CodexDiscoveryRunError::Cleanup)?;
            let admitted = match class {
                OperationClass::Ephemeral => !admission.ephemeral,
                OperationClass::Live => admission.live < LIVE_OPERATIONS,
            };
            if !admitted {
                return Err(CodexDiscoveryRunError::Busy);
            }
            match class {
                OperationClass::Ephemeral => admission.ephemeral = true,
                OperationClass::Live => admission.live += 1,
            }
        }
        let admission = AdmissionLease {
            admission: Arc::clone(&self.admission),
            class,
        };
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(CodexDiscoveryRunError::Unavailable);
        }
        Ok(PreparedCodexOperation {
            invalidation_epoch: self.invalidation_epoch.load(Ordering::Acquire),
            class,
            cancelled: Arc::new(AtomicBool::new(false)),
            _admission: admission,
        })
    }

    pub(super) fn begin(
        self: &Arc<Self>,
        prepared: &PreparedCodexOperation,
    ) -> Result<ActiveCodexOperation, CodexDiscoveryRunError> {
        self.validate_admission(prepared)?;
        let mut active = self
            .active
            .lock()
            .map_err(|_| CodexDiscoveryRunError::Cleanup)?;
        self.validate_admission(prepared)?;
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(CodexDiscoveryRunError::Unavailable);
        }
        let admitted = active.count(prepared.class)
            < match prepared.class {
                OperationClass::Ephemeral => 1,
                OperationClass::Live => LIVE_OPERATIONS,
            };
        if !admitted {
            return Err(CodexDiscoveryRunError::Busy);
        }
        let id = active.next_id;
        active.next_id = active.next_id.wrapping_add(1);
        active.running.push(OperationSlot {
            id,
            class: prepared.class,
            cancel_requested: false,
            cancelled: Arc::clone(&prepared.cancelled),
            cancellation: None,
            settlement: Arc::new(Mutex::new(None)),
        });
        Ok(ActiveCodexOperation {
            gate: Arc::clone(self),
            id,
            settled: false,
        })
    }

    pub(super) fn allocate_runtime_epoch(&self) -> Result<RuntimeEpoch, CodexDiscoveryRunError> {
        let epoch = self.next_runtime_epoch.fetch_add(1, Ordering::AcqRel);
        RuntimeEpoch::new(epoch).map_err(|_| CodexDiscoveryRunError::Transport)
    }

    pub(super) fn validate_admission(
        &self,
        prepared: &PreparedCodexOperation,
    ) -> Result<(), CodexDiscoveryRunError> {
        if prepared.cancelled.load(Ordering::Acquire) {
            return Err(CodexDiscoveryRunError::Timeout);
        }
        self.validate_epoch(prepared.invalidation_epoch)
    }

    pub(super) fn validate_epoch(&self, expected: u64) -> Result<(), CodexDiscoveryRunError> {
        if !self.is_current(expected) {
            return Err(CodexDiscoveryRunError::Drift);
        }
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(CodexDiscoveryRunError::Unavailable);
        }
        Ok(())
    }

    pub(super) fn is_current(&self, expected: u64) -> bool {
        self.invalidation_epoch.load(Ordering::Acquire) == expected
    }

    pub(super) fn prepared_epoch(prepared: &PreparedCodexOperation) -> u64 {
        prepared.invalidation_epoch
    }

    pub(super) fn current_epoch(&self) -> u64 {
        self.invalidation_epoch.load(Ordering::Acquire)
    }
}
