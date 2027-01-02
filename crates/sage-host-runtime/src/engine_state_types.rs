//! Leaf state containers and protocol/mode enums shared across `sage-host-runtime`.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use sage_acp_service::QuotaProbeTrigger;
use sage_core::sync::lock;
use sage_host_protocol::id::RemoteServerKind;
use sage_host_protocol::rpc::{HostRpcError, WirePermissionDecision, WireSessionImportStatus};
use sage_process::process_tree::ProcessTree;
use tokio::task::{AbortHandle, JoinHandle};

pub(crate) use crate::harness_login::RunningLogins;

pub(crate) const MAX_TRACKED_SENDS: usize = 32;
pub(crate) const MAX_LEDGER_ENTRIES: usize = 512;
pub(crate) const INITIAL_CREDIT_BYTES: u64 = 262_144;
pub(crate) const STREAM_CHUNK_BYTES: usize = 32_768;
pub(crate) const STREAM_CHANNEL_CAP: usize = 128;
pub(crate) const MAX_CREDIT_BYTES: u64 = (STREAM_CHANNEL_CAP * STREAM_CHUNK_BYTES) as u64;
pub(crate) const MAX_OPEN_REMOTE_PTYS: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostRunMode {
    InProcess,
    Daemon {
        idle_exit_secs: u64,
        started_by_us: bool,
        server_kind: RemoteServerKind,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalStreamEvent {
    Data { stream_seq: u64, chunk: Vec<u8> },
    Ended,
}

pub(crate) struct TrackedSend {
    pub project_id: String,
    pub cancelled: Arc<AtomicBool>,
    pub delivery: AbortHandle,
    pub report: JoinHandle<()>,
}

impl TrackedSend {
    pub(crate) async fn end(self) -> String {
        self.cancelled.store(true, Ordering::Release);
        self.delivery.abort();
        let _ = self.report.await;
        self.project_id
    }
}

#[derive(Default)]
pub(crate) struct ActiveSends {
    pub(crate) entries: HashMap<String, TrackedSend>,
}

impl ActiveSends {
    pub(crate) fn insert(&mut self, chat_id: String, send: TrackedSend) {
        if self.entries.len() >= MAX_TRACKED_SENDS {
            self.entries.retain(|_, s| !s.report.is_finished());
        }
        if self.entries.len() >= MAX_TRACKED_SENDS
            && let Some(evict) = self.entries.keys().next().cloned()
        {
            self.entries.remove(&evict);
        }
        self.entries.insert(chat_id, send);
    }
}

pub(crate) enum IntentReserveOutcome {
    Reserved(tokio::sync::watch::Sender<Option<Result<(), HostRpcError>>>),
    InFlight(tokio::sync::watch::Receiver<Option<Result<(), HostRpcError>>>),
    AlreadyCommitted,
}

#[derive(Default)]
pub(crate) struct BoundedIntentLedger {
    in_flight: HashMap<String, tokio::sync::watch::Receiver<Option<Result<(), HostRpcError>>>>,
    order: VecDeque<String>,
    entries: HashMap<String, (String, String)>,
}

impl BoundedIntentLedger {
    pub(crate) fn try_reserve(&mut self, intent_id: &str) -> IntentReserveOutcome {
        if self.entries.contains_key(intent_id) {
            return IntentReserveOutcome::AlreadyCommitted;
        }
        if let Some(rx) = self.in_flight.get(intent_id) {
            return IntentReserveOutcome::InFlight(rx.clone());
        }
        let (tx, rx) = tokio::sync::watch::channel(None);
        self.in_flight.insert(intent_id.to_owned(), rx);
        IntentReserveOutcome::Reserved(tx)
    }

    pub(crate) fn release_in_flight(&mut self, intent_id: &str) {
        self.in_flight.remove(intent_id);
    }

    pub(crate) fn commit(&mut self, intent_id: String, project_id: String, chat_id: String) {
        self.in_flight.remove(&intent_id);
        if self.entries.contains_key(&intent_id) {
            return;
        }
        while self.order.len() >= MAX_LEDGER_ENTRIES {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
        self.order.push_back(intent_id.clone());
        self.entries.insert(intent_id, (project_id, chat_id));
    }
}

pub(crate) type PermissionLedgerKey = (String, String, String, String, String);

#[derive(Default)]
pub(crate) struct BoundedPermissionLedger {
    order: VecDeque<PermissionLedgerKey>,
    entries: HashMap<PermissionLedgerKey, WirePermissionDecision>,
}

impl BoundedPermissionLedger {
    pub(crate) fn get(&self, key: &PermissionLedgerKey) -> Option<&WirePermissionDecision> {
        self.entries.get(key)
    }

    pub(crate) fn record(&mut self, key: PermissionLedgerKey, decision: WirePermissionDecision) {
        if let std::collections::hash_map::Entry::Occupied(mut e) = self.entries.entry(key.clone())
        {
            e.insert(decision);
            return;
        }
        while self.order.len() >= MAX_LEDGER_ENTRIES {
            if let Some(old) = self.order.pop_front() {
                self.entries.remove(&old);
            }
        }
        self.order.push_back(key.clone());
        self.entries.insert(key, decision);
    }
}

#[derive(Default)]
pub(crate) struct RunningClones {
    pub(crate) cancels: Mutex<Vec<(Option<String>, Arc<AtomicBool>)>>,
    pub(crate) ended: Condvar,
}

impl RunningClones {
    pub(crate) fn list(&self) -> MutexGuard<'_, Vec<(Option<String>, Arc<AtomicBool>)>> {
        self.cancels.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Default)]
pub(crate) struct QuotaProbeQueue {
    in_flight: bool,
    pending_manual: bool,
    pending_background: bool,
    pending_on_demand: Vec<String>,
}

impl QuotaProbeQueue {
    pub(crate) fn enqueue(&mut self, trigger: QuotaProbeTrigger) -> Option<QuotaProbeTrigger> {
        if !self.in_flight {
            self.in_flight = true;
            return Some(trigger);
        }
        if self.pending_manual {
            return None;
        }
        match trigger {
            QuotaProbeTrigger::ManualRefresh => {
                self.pending_manual = true;
                self.pending_background = false;
                self.pending_on_demand.clear();
            }
            QuotaProbeTrigger::Background => {
                self.pending_background = true;
            }
            QuotaProbeTrigger::OnDemand { harness_id } => {
                if !self.pending_on_demand.contains(&harness_id)
                    && self.pending_on_demand.len() < sage_acp_core::KNOWN_HARNESS_SPECS.len()
                {
                    self.pending_on_demand.push(harness_id);
                }
            }
        }
        None
    }

    pub(crate) fn finish_and_take_next(&mut self) -> Option<QuotaProbeTrigger> {
        if self.pending_manual {
            self.pending_manual = false;
            return Some(QuotaProbeTrigger::ManualRefresh);
        }
        if !self.pending_on_demand.is_empty() {
            let harness_id = self.pending_on_demand.remove(0);
            return Some(QuotaProbeTrigger::OnDemand { harness_id });
        }
        if self.pending_background {
            self.pending_background = false;
            return Some(QuotaProbeTrigger::Background);
        }
        self.in_flight = false;
        None
    }

    pub(crate) fn reset(&mut self) {
        self.in_flight = false;
        self.pending_manual = false;
        self.pending_background = false;
        self.pending_on_demand.clear();
    }
}

pub(crate) struct RunningInstall {
    pub(crate) install_id: String,
    pub(crate) harness_id: String,
    pub(crate) cancelled: AtomicBool,
    pub(crate) output: Arc<Mutex<Vec<u8>>>,
    pub(crate) tree: ProcessTree,
}

impl RunningInstall {
    pub(crate) fn abort(&self) {
        self.cancelled.store(true, Ordering::Release);
        self.tree.terminate();
    }
}

#[derive(Default)]
pub(crate) struct HarnessInstallManager {
    pub(crate) active: Mutex<HashMap<String, Arc<RunningInstall>>>,
}

impl HarnessInstallManager {
    pub(crate) fn remove_if_current(&self, harness_id: &str, install_id: &str) {
        let mut active = lock(&self.active);
        if active
            .get(harness_id)
            .is_some_and(|e| e.install_id == install_id)
        {
            active.remove(harness_id);
        }
    }

    pub(crate) fn cancel(&self, install_id: &str) {
        let target = lock(&self.active)
            .values()
            .find(|e| e.install_id == install_id)
            .cloned();
        if let Some(install) = target {
            install.abort();
        }
    }

    pub(crate) fn cancel_all(&self) {
        let entries: Vec<_> = lock(&self.active).drain().map(|(_, v)| v).collect();
        for install in entries {
            install.abort();
        }
    }
}

#[derive(Default)]
pub(crate) struct ActiveImportJob {
    pub(crate) status: WireSessionImportStatus,
    pub(crate) cancel: Option<Arc<AtomicBool>>,
}

#[derive(Default)]
pub(crate) struct SessionImportManager {
    pub(crate) active: Mutex<ActiveImportJob>,
}

impl SessionImportManager {
    pub(crate) fn cancel_all(&self) {
        let guard = lock(&self.active);
        if let Some(flag) = guard.cancel.as_ref() {
            flag.store(true, Ordering::Release);
        }
    }

    pub(crate) fn current_status(&self) -> WireSessionImportStatus {
        lock(&self.active).status.clone()
    }

    pub(crate) fn update_status(&self, status: &WireSessionImportStatus) {
        lock(&self.active).status = status.clone();
    }

    pub(crate) fn finish_job(&self, status: WireSessionImportStatus) {
        let mut guard = lock(&self.active);
        guard.status = status;
        guard.cancel = None;
    }
}
