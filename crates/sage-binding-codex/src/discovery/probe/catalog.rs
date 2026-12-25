use std::{
    sync::{Arc, Mutex, atomic::AtomicUsize},
    time::{Duration, Instant},
};

use sage_acp_protocol::{access_mode::SessionAccessMode, usage::UsageSnapshot};
use sage_domain::harness::ModelOption;

use sage_core::sync::lock;

use super::{probe, probe_usage_only};
use crate::{
    AdmittedCodexBinding,
    discovery::{CodexAccountSnapshot, CodexDiscoveryModel, runner::CodexDiscoveryDeadline},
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
    generation: u64,
    revision: u64,
    listed: Option<([u8; 32], Listed)>,
    signed_out: Option<[u8; 32]>,
    usage: Option<([u8; 32], Instant, UsageSnapshot)>,
    forbidden_modes: Option<([u8; 32], Vec<SessionAccessMode>)>,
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

#[derive(Debug, Default)]
pub struct CodexModelCatalog {
    state: Mutex<CatalogState>,
    probing: Mutex<()>,
    pub(super) unresolved: Arc<AtomicUsize>,
}

impl CodexModelCatalog {
    pub fn known(&self, binding_digest: [u8; 32]) -> Option<Vec<ModelOption>> {
        lock(&self.state).models(binding_digest)
    }

    pub fn probed(&self, binding: &AdmittedCodexBinding) -> Option<Vec<ModelOption>> {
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
        let mut state = lock(&self.state);
        if state.generation != generation {
            return None;
        }
        let signed_out = probed
            .as_ref()
            .is_some_and(|account| account.content.account == CodexAccountSnapshot::SignedOut);
        let models = probed.and_then(|account| {
            state.forbidden_modes = Some((digest, account.forbidden_modes));
            if let Some(snapshot) = account.usage {
                state.store_usage(digest, snapshot);
            }
            let models = account.content.models.iter();
            let models: Vec<_> = models
                .map(|model| (&CodexDiscoveryModel::from(model)).into())
                .collect();
            (!models.is_empty()).then_some(models)
        });
        if state.revision != revision {
            return state.models(digest);
        }
        let listed = models
            .clone()
            .map_or_else(|| Listed::Failed(Instant::now()), Listed::Models);
        state.store(digest, listed);
        state.signed_out = signed_out.then_some(digest);
        models
    }

    pub fn signed_out(&self, binding_digest: [u8; 32]) -> bool {
        lock(&self.state).signed_out == Some(binding_digest)
    }

    /// Lets the next listing ask a signed-out Codex again. Returns whether there is one.
    pub fn recheck_signed_out(&self) -> bool {
        let mut state = lock(&self.state);
        if state.signed_out.is_some() {
            state.listed = None;
        }
        state.signed_out.is_some()
    }

    pub fn forbidden_modes(&self, binding_digest: [u8; 32]) -> Vec<SessionAccessMode> {
        match &lock(&self.state).forbidden_modes {
            Some((digest, modes)) if *digest == binding_digest => modes.clone(),
            _ => Vec::new(),
        }
    }

    pub fn known_usage(&self, binding_digest: [u8; 32]) -> Option<UsageSnapshot> {
        lock(&self.state).known_usage(binding_digest)
    }

    pub fn probe_usage(&self, binding: &AdmittedCodexBinding) -> Option<UsageSnapshot> {
        match self.probe_usage_outcome(binding) {
            sage_acp_protocol::usage::UsageProbeOutcome::Limits(s) => Some(s),
            _ => None,
        }
    }

    pub fn probe_usage_outcome(
        &self,
        binding: &AdmittedCodexBinding,
    ) -> sage_acp_protocol::usage::UsageProbeOutcome {
        use sage_acp_protocol::usage::UsageProbeOutcome;
        let digest = binding.binding_digest();
        if let Some(fresh) = lock(&self.state).fresh_usage(digest) {
            return UsageProbeOutcome::Limits(fresh);
        }
        let _probing = lock(&self.probing);
        if let Some(fresh) = lock(&self.state).fresh_usage(digest) {
            return UsageProbeOutcome::Limits(fresh);
        }
        let generation = lock(&self.state).generation;
        let outcome = CodexDiscoveryDeadline::starting_now(PROBE_OPERATION, PROBE_CLEANUP)
            .map_or(UsageProbeOutcome::TransientFailure, |deadline| {
                probe_usage_only(binding, deadline, &self.unresolved)
            });
        let mut state = lock(&self.state);
        if state.generation != generation {
            return UsageProbeOutcome::TransientFailure;
        }
        match &outcome {
            UsageProbeOutcome::Limits(snapshot) => state.store_usage(digest, snapshot.clone()),
            UsageProbeOutcome::Unavailable => state.usage = None,
            UsageProbeOutcome::TransientFailure => {}
        }
        outcome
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

    pub fn generation(&self) -> u64 {
        lock(&self.state).generation
    }

    /// Keeps what a chat start learned; `None` when Codex is signed out.
    pub fn refresh(
        &self,
        generation: u64,
        binding_digest: [u8; 32],
        models: Option<Vec<ModelOption>>,
    ) -> bool {
        let mut state = lock(&self.state);
        if state.generation != generation {
            return false;
        }
        state.signed_out = models.is_none().then_some(binding_digest);
        if let Some(models) = models {
            state.store(binding_digest, Listed::Models(models));
        }
        true
    }

    pub fn forget(&self) {
        let mut state = lock(&self.state);
        state.generation = state.generation.wrapping_add(1);
        state.listed = None;
        state.signed_out = None;
        state.usage = None;
        state.forbidden_modes = None;
    }
}
