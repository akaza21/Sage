use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;

use sage_acp_core::TreeExit;
use sage_acp_protocol::contract::RuntimeEpoch;
use sage_acp_runtime::RunnerControl;
use sage_binding_codex::CodexDiscoveryRunError;
use sage_core::sync::lock;

type Outcome = Result<(), CodexDiscoveryRunError>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OperationClass {
    Ephemeral,
    Live,
}

impl OperationClass {
    fn limit(self) -> usize {
        match self {
            Self::Ephemeral => 1,
            Self::Live => super::LIVE_RUNTIME_LANES,
        }
    }
}

struct AdmissionLease {
    admitted: Arc<Mutex<[usize; 2]>>,
    class: OperationClass,
}

impl Drop for AdmissionLease {
    fn drop(&mut self) {
        lock(&self.admitted)[self.class as usize] -= 1;
    }
}

pub(super) struct PreparedCodexOperation {
    pub(super) invalidation_epoch: u64,
    cancelled: Arc<AtomicBool>,
    admission: AdmissionLease,
}

struct OperationSlot {
    id: u64,
    class: OperationClass,
    cancel_requested: bool,
    cancelled: Arc<AtomicBool>,
    cancellation: Option<RunnerControl>,
}

impl OperationSlot {
    fn request_cancel(&mut self) -> Option<RunnerControl> {
        self.cancel_requested = true;
        self.cancellation.clone()
    }
}

struct ActiveState {
    next_id: u64,
    running: Vec<OperationSlot>,
    ephemeral_outcome: Outcome,
}

impl ActiveState {
    fn count(&self, class: OperationClass) -> usize {
        let same = |slot: &&OperationSlot| slot.class == class;
        self.running.iter().filter(same).count()
    }
}

pub(super) struct ActiveCodexOperation {
    gate: Arc<CodexOperationGate>,
    id: u64,
    outcome: Outcome,
}

impl ActiveCodexOperation {
    pub(super) fn register_control(&self, cancellation: RunnerControl) -> Outcome {
        let mut active = lock(&self.gate.active);
        let slot = active
            .running
            .iter_mut()
            .find(|slot| slot.id == self.id && slot.cancellation.is_none())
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

    pub(super) fn settle(mut self, outcome: Outcome) {
        self.outcome = outcome;
    }
}

impl Drop for ActiveCodexOperation {
    fn drop(&mut self) {
        let mut active = lock(&self.gate.active);
        let finished = active.running.iter().position(|slot| slot.id == self.id);
        if let Some(index) = finished
            && active.running.remove(index).class == OperationClass::Ephemeral
        {
            active.ephemeral_outcome = self.outcome;
        }
        self.gate.active_changed.notify_all();
    }
}

pub(in crate::service) struct CancelOnDrop {
    gate: Arc<CodexOperationGate>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        let cancellation = {
            let mut active = lock(&self.gate.active);
            self.cancelled.store(true, Ordering::Release);
            active
                .running
                .iter_mut()
                .find(|slot| Arc::ptr_eq(&slot.cancelled, &self.cancelled))
                .and_then(OperationSlot::request_cancel)
        };
        let _ = stop(cancellation);
    }
}

fn stop(controls: impl IntoIterator<Item = RunnerControl>) -> Outcome {
    let mut outcome = Ok(());
    for control in controls {
        if control
            .request_termination(TreeExit::ParentShutdown)
            .is_err()
        {
            outcome = Err(CodexDiscoveryRunError::Cleanup);
        }
    }
    outcome
}

pub(super) struct CodexOperationGate {
    admitted: Arc<Mutex<[usize; 2]>>,
    next_runtime_epoch: AtomicU64,
    invalidation_epoch: AtomicU64,
    shutting_down: AtomicBool,
    active: Mutex<ActiveState>,
    active_changed: Condvar,
}

impl CodexOperationGate {
    pub(super) fn new() -> Arc<Self> {
        Arc::new(Self {
            admitted: Arc::default(),
            next_runtime_epoch: AtomicU64::new(1),
            invalidation_epoch: AtomicU64::new(1),
            shutting_down: AtomicBool::new(false),
            active: Mutex::new(ActiveState {
                next_id: 0,
                running: Vec::new(),
                ephemeral_outcome: Ok(()),
            }),
            active_changed: Condvar::new(),
        })
    }

    pub(super) fn prepare(
        &self,
        class: OperationClass,
    ) -> Result<PreparedCodexOperation, CodexDiscoveryRunError> {
        self.ensure_running()?;
        {
            let mut admitted = lock(&self.admitted);
            let count = &mut admitted[class as usize];
            if *count >= class.limit() {
                return Err(CodexDiscoveryRunError::Busy);
            }
            *count += 1;
        }
        let admission = AdmissionLease {
            admitted: Arc::clone(&self.admitted),
            class,
        };
        self.ensure_running()?;
        Ok(PreparedCodexOperation {
            invalidation_epoch: self.current_epoch(),
            cancelled: Arc::default(),
            admission,
        })
    }

    pub(super) fn begin(
        self: &Arc<Self>,
        prepared: &PreparedCodexOperation,
    ) -> Result<ActiveCodexOperation, CodexDiscoveryRunError> {
        let mut active = lock(&self.active);
        self.validate_admission(prepared)?;
        let class = prepared.admission.class;
        if active.count(class) >= class.limit() {
            return Err(CodexDiscoveryRunError::Busy);
        }
        let id = active.next_id;
        active.next_id = id.wrapping_add(1);
        active.running.push(OperationSlot {
            id,
            class,
            cancel_requested: false,
            cancelled: Arc::clone(&prepared.cancelled),
            cancellation: None,
        });
        Ok(ActiveCodexOperation {
            gate: Arc::clone(self),
            id,
            outcome: Err(CodexDiscoveryRunError::Cleanup),
        })
    }

    pub(super) fn allocate_runtime_epoch(&self) -> Result<RuntimeEpoch, CodexDiscoveryRunError> {
        let epoch = self.next_runtime_epoch.fetch_add(1, Ordering::AcqRel);
        RuntimeEpoch::new(epoch).map_err(|_| CodexDiscoveryRunError::Transport)
    }

    fn ensure_running(&self) -> Outcome {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(CodexDiscoveryRunError::Unavailable);
        }
        Ok(())
    }

    pub(super) fn validate_admission(&self, prepared: &PreparedCodexOperation) -> Outcome {
        if prepared.cancelled.load(Ordering::Acquire) {
            return Err(CodexDiscoveryRunError::Timeout);
        }
        self.validate_epoch(prepared.invalidation_epoch)
    }

    pub(super) fn validate_epoch(&self, expected: u64) -> Outcome {
        if self.current_epoch() != expected {
            return Err(CodexDiscoveryRunError::Drift);
        }
        self.ensure_running()
    }

    pub(super) fn current_epoch(&self) -> u64 {
        self.invalidation_epoch.load(Ordering::Acquire)
    }

    pub(super) fn cancel_on_drop(
        self: &Arc<Self>,
        prepared: &PreparedCodexOperation,
    ) -> CancelOnDrop {
        CancelOnDrop {
            gate: Arc::clone(self),
            cancelled: Arc::clone(&prepared.cancelled),
        }
    }

    fn cancel(&self, cancelled: impl Fn(OperationClass) -> bool) -> Outcome {
        let controls: Vec<_> = {
            let mut active = lock(&self.active);
            self.invalidation_epoch.fetch_add(1, Ordering::AcqRel);
            let slots = active.running.iter_mut();
            slots
                .filter(|slot| cancelled(slot.class))
                .filter_map(OperationSlot::request_cancel)
                .collect()
        };
        stop(controls)
    }

    pub(super) fn invalidate(&self) {
        let _ = self.cancel(|_| true);
    }

    pub(super) fn shutdown(&self, timeout: Duration) -> Outcome {
        self.shutting_down.store(true, Ordering::Release);
        let probing = |active: &ActiveState| active.count(OperationClass::Ephemeral) > 0;
        let was_probing = probing(&lock(&self.active));
        let stopped = self.cancel(|class| class == OperationClass::Ephemeral);
        if !was_probing {
            return stopped;
        }
        let (active, _) = self
            .active_changed
            .wait_timeout_while(lock(&self.active), timeout, |active| probing(active))
            .map_err(|_| CodexDiscoveryRunError::Cleanup)?;
        if probing(&active) {
            return stopped.and(Err(CodexDiscoveryRunError::Timeout));
        }
        stopped.and(active.ephemeral_outcome)
    }
}
