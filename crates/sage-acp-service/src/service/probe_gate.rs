//! Bounded speculative prewarm scheduling and single-flight TTL probe sharing (`#1436`).
//!
//! Coordinates concurrent model, slash-command, and provider-usage probes by canonical
//! `(harness_id, kind, scope)` keys without branching protocol behavior on harness names.

use std::collections::{HashMap, VecDeque};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use sage_core::sync::lock;

mod slots;
use slots::{EpochPair, InFlight, SpeculativeSlots};
pub use slots::{
    HarnessProbeKey, ProbeCoordinatorStats, ProbeKind, ProbePriority, order_prewarm_targets,
};

/// Maximum simultaneous speculative background probes (prewarm or background quota polling).
pub const MAX_SPECULATIVE_PROBES: usize = 2;

/// Default short TTL for in-memory single-flight model and command probe results.
pub const DEFAULT_PROBE_CACHE_TTL: Duration = Duration::from_secs(30);

/// Default freshness window for unsolicited background provider quota probes.
pub const DEFAULT_QUOTA_FRESHNESS_TTL: Duration = Duration::from_secs(60);

const MAX_PROBE_CACHE_ENTRIES: usize = 64;
const MAX_HARNESS_GENERATIONS: usize = 64;

struct CachedProbe<T> {
    value: T,
    expires_at: Instant,
    epoch: EpochPair,
    inserted_seq: u64,
}

struct CoordinatorState<T> {
    global_generation: u64,
    harness_generations: HashMap<String, u64>,
    next_seq: u64,
    cache: HashMap<HarnessProbeKey, CachedProbe<T>>,
    in_flight: HashMap<HarnessProbeKey, Arc<InFlight<T>>>,
    shared_joins: u64,
    executed_probes: u64,
    cache_hits: u64,
}

impl<T> Default for CoordinatorState<T> {
    fn default() -> Self {
        Self {
            global_generation: 1,
            harness_generations: HashMap::new(),
            next_seq: 1,
            cache: HashMap::new(),
            in_flight: HashMap::new(),
            shared_joins: 0,
            executed_probes: 0,
            cache_hits: 0,
        }
    }
}

impl<T> CoordinatorState<T> {
    fn epoch_for(&self, harness_id: &str) -> EpochPair {
        let per_harness = self
            .harness_generations
            .get(harness_id)
            .copied()
            .unwrap_or(0);
        (self.global_generation, per_harness)
    }
}

struct FlightCleanupGuard<'a, T: Clone + Send + Sync + 'static> {
    coordinator: &'a ProbeCoordinator<T>,
    key: HarnessProbeKey,
    flight: Arc<InFlight<T>>,
    completed: bool,
}

impl<T: Clone + Send + Sync + 'static> Drop for FlightCleanupGuard<'_, T> {
    fn drop(&mut self) {
        if !self.completed {
            self.coordinator.remove_flight(&self.key, &self.flight);
            self.flight.finish(None);
        }
    }
}

/// Thread-safe single-flight + bounded-concurrency + short-TTL probe coordinator.
pub struct ProbeCoordinator<T: Clone + Send + Sync + 'static> {
    state: Mutex<CoordinatorState<T>>,
    slots: SpeculativeSlots,
    ttl_ms: AtomicU64,
    stopped: AtomicBool,
}

impl<T: Clone + Send + Sync + 'static> ProbeCoordinator<T> {
    pub fn new(ttl: Duration, max_speculative: usize) -> Self {
        Self {
            state: Mutex::new(CoordinatorState::default()),
            slots: SpeculativeSlots::new(max_speculative),
            ttl_ms: AtomicU64::new(u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX)),
            stopped: AtomicBool::new(false),
        }
    }

    pub fn ttl(&self) -> Duration {
        Duration::from_millis(self.ttl_ms.load(Ordering::Acquire))
    }

    pub fn set_ttl(&self, ttl: Duration) {
        let ms = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX);
        self.ttl_ms.store(ms, Ordering::Release);
    }

    pub fn max_speculative(&self) -> usize {
        self.slots.limit
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    /// Runs `probe` or joins an equivalent in-flight probe for `key`, returning a fresh cached
    /// value when `!force_refresh`. Returns `None` only if the coordinator was shut down.
    pub fn run_or_join(
        &self,
        key: HarnessProbeKey,
        priority: ProbePriority,
        force_refresh: bool,
        is_cacheable: impl Fn(&T) -> bool,
        probe: impl FnOnce() -> T,
    ) -> Option<T> {
        if self.is_stopped() {
            return None;
        }
        let now = Instant::now();
        let (flight, flight_epoch) = {
            let mut state = lock(&self.state);
            if self.is_stopped() {
                return None;
            }
            let current_epoch = state.epoch_for(&key.harness_id);
            if !force_refresh
                && let Some(entry) = state.cache.get(&key)
                && entry.epoch == current_epoch
                && entry.expires_at > now
            {
                let value = entry.value.clone();
                state.cache_hits += 1;
                return Some(value);
            }
            if let Some(existing) = state.in_flight.get(&key)
                && existing.epoch == current_epoch
            {
                let existing = Arc::clone(existing);
                state.shared_joins += 1;
                drop(state);
                return existing.wait(&self.stopped);
            }
            let created = InFlight::new(current_epoch);
            state.in_flight.insert(key.clone(), Arc::clone(&created));
            (created, current_epoch)
        };

        let mut cleanup = FlightCleanupGuard {
            coordinator: self,
            key: key.clone(),
            flight: Arc::clone(&flight),
            completed: false,
        };

        let _slot = match priority {
            ProbePriority::Speculative => Some(self.slots.acquire(&self.stopped)?),
            ProbePriority::Interactive => None,
        };
        if self.is_stopped() {
            return None;
        }
        {
            lock(&self.state).executed_probes += 1;
        }
        let result = probe();
        let ttl = self.ttl();
        let cacheable = is_cacheable(&result);
        {
            let mut state = lock(&self.state);
            if state
                .in_flight
                .get(&key)
                .is_some_and(|active| Arc::ptr_eq(active, &flight))
            {
                state.in_flight.remove(&key);
            }
            if !self.is_stopped()
                && state.epoch_for(&key.harness_id) == flight_epoch
                && cacheable
                && !ttl.is_zero()
            {
                insert_bounded_cache(&mut state, key, result.clone(), flight_epoch, ttl);
            }
        }
        cleanup.completed = true;
        flight.finish(Some(result.clone()));
        Some(result)
    }

    /// Executes speculative prewarm work in priority order (preferred harness first), skipping
    /// `usage_probe_on_demand_only` harnesses from curated metadata, using at most
    /// `max_speculative()` concurrent worker threads.
    pub fn prewarm_ordered<F>(
        &self,
        harness_ids: &[String],
        preferred_harness_id: Option<&str>,
        probe: F,
    ) where
        F: Fn(&str) + Send + Sync,
    {
        if self.is_stopped() {
            return;
        }
        let ordered = order_prewarm_targets(harness_ids, preferred_harness_id);
        if ordered.is_empty() {
            return;
        }
        let workers = ordered.len().min(self.slots.limit);
        let queue = Mutex::new(VecDeque::from(ordered));
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let queue = &queue;
                let probe = &probe;
                scope.spawn(move || {
                    while !self.is_stopped() {
                        let next = lock(queue).pop_front();
                        let Some(harness_id) = next else {
                            break;
                        };
                        probe(&harness_id);
                    }
                });
            }
        });
    }

    pub fn invalidate_harness(&self, harness_id: &str) {
        let mut state = lock(&self.state);
        if !state.harness_generations.contains_key(harness_id)
            && state.harness_generations.len() >= MAX_HARNESS_GENERATIONS
        {
            state.global_generation = state.global_generation.wrapping_add(1).max(1);
            state.harness_generations.clear();
            state.cache.clear();
            return;
        }
        let entry = state
            .harness_generations
            .entry(harness_id.to_owned())
            .or_insert(0);
        *entry = entry.wrapping_add(1);
        state.cache.retain(|key, _| key.harness_id != harness_id);
    }

    pub fn invalidate_all(&self) {
        let mut state = lock(&self.state);
        state.global_generation = state.global_generation.wrapping_add(1).max(1);
        state.harness_generations.clear();
        state.cache.clear();
    }

    pub fn shutdown(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let flights: Vec<Arc<InFlight<T>>> = {
            let mut state = lock(&self.state);
            state.cache.clear();
            state.in_flight.drain().map(|(_, f)| f).collect()
        };
        for flight in flights {
            flight.finish(None);
        }
        self.slots.notify_all();
    }

    pub fn stats(&self) -> ProbeCoordinatorStats {
        let state = lock(&self.state);
        ProbeCoordinatorStats {
            active_flights: state.in_flight.len(),
            active_speculative: self.slots.active_count(),
            cached_entries: state.cache.len(),
            shared_joins: state.shared_joins,
            executed_probes: state.executed_probes,
            cache_hits: state.cache_hits,
        }
    }

    fn remove_flight(&self, key: &HarnessProbeKey, flight: &Arc<InFlight<T>>) {
        let mut state = lock(&self.state);
        if state
            .in_flight
            .get(key)
            .is_some_and(|active| Arc::ptr_eq(active, flight))
        {
            state.in_flight.remove(key);
        }
    }
}

fn insert_bounded_cache<T>(
    state: &mut CoordinatorState<T>,
    key: HarnessProbeKey,
    value: T,
    epoch: EpochPair,
    ttl: Duration,
) {
    let now = Instant::now();
    let global_gen = state.global_generation;
    let harness_gens = &state.harness_generations;
    state.cache.retain(|k, entry| {
        let expected = (
            global_gen,
            harness_gens.get(&k.harness_id).copied().unwrap_or(0),
        );
        entry.epoch == expected && entry.expires_at > now
    });
    if !state.cache.contains_key(&key)
        && state.cache.len() >= MAX_PROBE_CACHE_ENTRIES
        && let Some(oldest) = state
            .cache
            .iter()
            .min_by_key(|(_, entry)| entry.inserted_seq)
            .map(|(k, _)| k.clone())
    {
        state.cache.remove(&oldest);
    }
    let seq = state.next_seq;
    state.next_seq = state.next_seq.wrapping_add(1);
    state.cache.insert(
        key,
        CachedProbe {
            value,
            expires_at: now + ttl,
            epoch,
            inserted_seq: seq,
        },
    );
}
