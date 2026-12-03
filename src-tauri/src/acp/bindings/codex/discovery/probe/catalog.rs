use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::AtomicUsize},
    time::{Duration, Instant},
};

use sage_acp_protocol::usage::UsageSnapshot;
use sage_domain::harness::ModelOption;

use super::{probe, probe_usage_only};
use crate::acp::bindings::codex::{
    AdmittedCodexBinding, discovery::runner::CodexDiscoveryDeadline,
};

const PROBE_OPERATION: Duration = Duration::from_secs(20);
pub(super) const PROBE_CLEANUP: Duration = Duration::from_secs(5);
const RETRY_AFTER: Duration = Duration::from_secs(60);
const USAGE_REFRESH_COOLDOWN: Duration = Duration::from_secs(10);

#[derive(Debug)]
enum Listed {
    Models(Vec<ModelOption>),
    Failed(Instant),
}

#[derive(Debug, Default)]
struct CatalogState {
    /// Advances when the account changes, so a listing read before then is
    /// not stored after it.
    generation: u64,
    /// Advances with every stored listing, so a probe that began before one
    /// does not replace it.
    revision: u64,
    listed: Option<([u8; 32], Listed)>,
    usage: Option<([u8; 32], Instant, UsageSnapshot)>,
}

impl CatalogState {
    fn store(&mut self, binding_digest: [u8; 32], listed: Listed) {
        self.revision = self.revision.wrapping_add(1);
        self.listed = Some((binding_digest, listed));
    }

    fn store_usage(&mut self, binding_digest: [u8; 32], snapshot: UsageSnapshot) {
        self.usage = Some((binding_digest, Instant::now(), snapshot));
    }

    fn known_usage(&self, binding_digest: [u8; 32]) -> Option<UsageSnapshot> {
        match &self.usage {
            Some((digest, _, snapshot)) if *digest == binding_digest => Some(snapshot.clone()),
            _ => None,
        }
    }

    fn fresh_usage(&self, binding_digest: [u8; 32]) -> Option<UsageSnapshot> {
        match &self.usage {
            Some((digest, at, snapshot))
                if *digest == binding_digest && at.elapsed() < USAGE_REFRESH_COOLDOWN =>
            {
                Some(snapshot.clone())
            }
            _ => None,
        }
    }

    fn models(&self, binding_digest: [u8; 32]) -> Option<Vec<ModelOption>> {
        match &self.listed {
            Some((digest, Listed::Models(models))) if *digest == binding_digest => {
                Some(models.clone())
            }
            _ => None,
        }
    }
}

/// The models the admitted Codex build lists before any session, by binding
/// digest: from a probe, or refreshed by a signed-in Project discovery.
#[derive(Debug, Default)]
pub(crate) struct CodexModelCatalog {
    state: Mutex<CatalogState>,
    /// Held while a probe runs, so concurrent lookups share its outcome.
    probing: Mutex<()>,
    /// Probe reader threads still running and killed roots a reaper thread
    /// is still waiting for.
    pub(super) unresolved: Arc<AtomicUsize>,
}

impl CodexModelCatalog {
    pub(crate) fn known(&self, binding_digest: [u8; 32]) -> Option<Vec<ModelOption>> {
        lock(&self.state).models(binding_digest)
    }

    /// `None` when the build could not be read; a later lookup probes again
    /// once [`RETRY_AFTER`] has passed.
    pub(crate) fn probed(&self, binding: &AdmittedCodexBinding) -> Option<Vec<ModelOption>> {
        self.probed_within(binding, PROBE_OPERATION, PROBE_CLEANUP)
    }

    pub(super) fn probed_within(
        &self,
        binding: &AdmittedCodexBinding,
        operation: Duration,
        cleanup: Duration,
    ) -> Option<Vec<ModelOption>> {
        let digest = binding.binding_digest();
        if let Some(known) = self.settled(digest) {
            return known;
        }
        let _probing = lock(&self.probing);
        if let Some(known) = self.settled(digest) {
            return known;
        }
        let (generation, revision) = {
            let state = lock(&self.state);
            (state.generation, state.revision)
        };
        let probed = CodexDiscoveryDeadline::starting_now(operation, cleanup)
            .ok()
            .and_then(|deadline| probe(binding, deadline, &self.unresolved));
        let (models, usage) = match probed {
            Some((models, usage)) => ((!models.is_empty()).then_some(models), usage),
            None => (None, None),
        };
        let mut state = lock(&self.state);
        if state.generation != generation {
            return None;
        }
        if let Some(snapshot) = usage {
            state.store_usage(digest, snapshot);
        }
        if state.revision != revision {
            return state.models(digest);
        }
        let listed = models
            .clone()
            .map_or_else(|| Listed::Failed(Instant::now()), Listed::Models);
        state.store(digest, listed);
        models
    }

    pub(crate) fn known_usage(&self, binding_digest: [u8; 32]) -> Option<UsageSnapshot> {
        lock(&self.state).known_usage(binding_digest)
    }

    pub(crate) fn probe_usage(&self, binding: &AdmittedCodexBinding) -> Option<UsageSnapshot> {
        let digest = binding.binding_digest();
        if let Some(fresh) = lock(&self.state).fresh_usage(digest) {
            return Some(fresh);
        }
        let _probing = lock(&self.probing);
        if let Some(fresh) = lock(&self.state).fresh_usage(digest) {
            return Some(fresh);
        }
        let generation = lock(&self.state).generation;
        let snapshot = CodexDiscoveryDeadline::starting_now(PROBE_OPERATION, PROBE_CLEANUP)
            .ok()
            .and_then(|deadline| probe_usage_only(binding, deadline, &self.unresolved));
        let mut state = lock(&self.state);
        if state.generation != generation {
            return None;
        }
        if let Some(snapshot) = snapshot.clone() {
            state.store_usage(digest, snapshot);
        }
        snapshot
    }

    fn settled(&self, binding_digest: [u8; 32]) -> Option<Option<Vec<ModelOption>>> {
        match &lock(&self.state).listed {
            Some((digest, Listed::Models(models))) if *digest == binding_digest => {
                Some(Some(models.clone()))
            }
            Some((digest, Listed::Failed(at)))
                if *digest == binding_digest && at.elapsed() < RETRY_AFTER =>
            {
                Some(None)
            }
            _ => None,
        }
    }

    pub(crate) fn generation(&self) -> u64 {
        lock(&self.state).generation
    }

    /// Stores what a signed-in discovery listed, unless the account changed
    /// after `generation` was read.
    pub(crate) fn refresh(
        &self,
        generation: u64,
        binding_digest: [u8; 32],
        models: Vec<ModelOption>,
    ) -> bool {
        let mut state = lock(&self.state);
        if state.generation != generation {
            return false;
        }
        state.store(binding_digest, Listed::Models(models));
        true
    }

    /// The account changed: drop its listing and refuse any read before now.
    pub(crate) fn forget(&self) {
        let mut state = lock(&self.state);
        state.generation = state.generation.wrapping_add(1);
        state.listed = None;
        state.usage = None;
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
