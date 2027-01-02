pub mod arena;
mod build;
mod cache;
mod patch;
mod patch_helpers;
pub mod query;
mod score;
mod walker;

use std::{
    sync::{
        Arc, Mutex, TryLockError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use walker::on_walker;

use crate::{
    dir_cache::{self, RootCacheKey},
    ignore_rules::IgnoreRules,
    path_glob::PathGlobs,
    root_identity_path,
};

use build::{Walk, WalkCache};
use cache::{
    DEFAULT_IDLE_EVICT_AFTER, IndexedRoot, MAX_INDEXED_FILES, ProjectIndex, Slot, TRIM_FROM,
    free_on_walker, invalidate_project_slot, lock_index,
};
pub use cache::{IndexInputs, MAX_CACHED_INDEX_BYTES, MAX_CACHED_INDEX_PROJECTS};
pub use patch::{MAX_TARGETED_PATCH_DIRS, PatchOutcome, notify_paths_changed, patch_dirty_dirs};

struct Walking {
    stop: Arc<AtomicBool>,
}

impl Drop for Walking {
    fn drop(&mut self) {
        let mut slot = lock_index();
        slot.walks
            .retain(|(_, stop)| !Arc::ptr_eq(stop, &self.stop));
    }
}

static BUILDING: Mutex<()> = Mutex::new(());
static LATEST_GENERATION: AtomicU64 = AtomicU64::new(0);

const WALKER_WAIT: Duration = Duration::from_secs(2);
const WAIT_CHECK: Duration = Duration::from_millis(5);
const MAX_CANCELLED_WALK_RETRIES: usize = 8;

#[derive(Clone, Copy)]
pub struct Ticket(u64);

pub fn ticket() -> Ticket {
    Ticket(lock_index().epoch)
}

fn begin_walk(slot: &mut Slot, project_id: &str) -> Walking {
    let stop = Arc::new(AtomicBool::new(false));
    slot.walks.push((project_id.to_owned(), Arc::clone(&stop)));
    Walking { stop }
}

pub fn forget_project(project_id: &str) {
    dir_cache::invalidate_project(project_id);
    let mut slot = lock_index();
    slot.note_forgotten(project_id);
    slot.stop_walks(|id| id == project_id);
    let dropped = slot.take_project(project_id);
    drop(slot);
    if let Some(index) = dropped {
        free_on_walker(index);
    }
}

/// Drops a project's cached index when watcher events create, delete, or overflow paths,
/// so the next Quick Open rebuilds from disk while clean projects serve in <1ms.
pub fn invalidate_project(project_id: &str) {
    invalidate_project_slot(project_id);
}

/// Updates whether `project_id` has an active, healthy workspace watcher.
/// Unwatched projects expire after `UNWATCHED_TTL` even while Quick Open stays active.
pub fn set_watched(project_id: &str, watched: bool) {
    lock_index().set_watched(project_id, watched);
}

/// Clears all watched-project markers on watcher shutdown.
pub fn clear_watched() {
    lock_index().watched.clear();
}

/// Marks `project_id` as the active focus while retaining up to `MAX_CACHED_INDEX_PROJECTS`
/// recently used indexes in the LRU cache.
pub fn focus_project(project_id: &str) {
    let mut slot = lock_index();
    slot.epoch += 1;
    slot.focus = Some((project_id.to_owned(), slot.epoch));
    slot.stop_walks(|id| id != project_id);
    let _ = slot.touch_project(project_id, Instant::now());
}

pub fn evict_if_idle(now: Instant) -> usize {
    evict_if_idle_with_pressure(now, false)
}

/// Evicts idle workspace path indexes, tightening the idle threshold from
/// 180s to 30s while the host is under sustained memory pressure.
pub fn evict_if_idle_with_pressure(now: Instant, under_memory_pressure: bool) -> usize {
    let max_idle = if under_memory_pressure {
        cache::PRESSURE_IDLE_EVICT_AFTER
    } else {
        DEFAULT_IDLE_EVICT_AFTER
    };
    evict_if_idle_after(now, max_idle)
}

pub fn evict_if_idle_after(now: Instant, max_idle: Duration) -> usize {
    let evicted = {
        let mut slot = lock_index();
        slot.evict_idle(now, max_idle)
    };
    let count = evicted.len();
    for index in evicted {
        free_on_walker(index);
    }
    count
}

fn claim_generation(generation: Option<u64>) -> bool {
    generation.is_none_or(|own| LATEST_GENERATION.fetch_max(own, Ordering::AcqRel) <= own)
}

fn superseded(generation: Option<u64>) -> bool {
    generation.is_some_and(|own| LATEST_GENERATION.load(Ordering::Acquire) > own)
}

pub struct Readied {
    pub built: bool,
    pub refreshing: bool,
    pub took: Duration,
}

fn ready(
    inputs: &IndexInputs,
    generation: Option<u64>,
    ticket: Ticket,
) -> Option<(Arc<ProjectIndex>, Readied)> {
    let started = Instant::now();
    let readied = |index, built| {
        let took = started.elapsed();
        Some((
            index,
            Readied {
                built,
                refreshing: false,
                took,
            },
        ))
    };
    if let Some(index) = current(inputs) {
        return readied(index, false);
    }
    let wanted =
        || !superseded(generation) && !lock_index().forgotten_since(&inputs.project_id, ticket.0);
    let _building = loop {
        match BUILDING.try_lock() {
            Ok(building) => break building,
            Err(TryLockError::Poisoned(poison)) => break poison.into_inner(),
            Err(TryLockError::WouldBlock) if wanted() => std::thread::sleep(WAIT_CHECK),
            Err(TryLockError::WouldBlock) => return None,
        }
    };
    if let Some(index) = current(inputs) {
        return readied(index, false);
    }
    let mut retries = 0;
    loop {
        let (walking, old) = {
            let mut slot = lock_index();
            if superseded(generation) || slot.forgotten_since(&inputs.project_id, ticket.0) {
                return None;
            }
            slot.stop_walks(|_| true);
            let old = slot.take_project(&inputs.project_id);
            (begin_walk(&mut slot, &inputs.project_id), old)
        };
        if let Some(old) = old {
            free_on_walker(old);
        }
        let built = walk(inputs, &walking.stop);
        let mut retry = false;
        let outcome = {
            let mut slot = lock_index();
            let cancelled = walking.stop.load(Ordering::Acquire);
            slot.walks
                .retain(|(_, stop)| !Arc::ptr_eq(stop, &walking.stop));
            if cancelled {
                if let Some(partial) = built {
                    free_on_walker(Arc::new(partial));
                }
                retry =
                    !superseded(generation) && !slot.forgotten_since(&inputs.project_id, ticket.0);
                None
            } else if slot.forgotten_since(&inputs.project_id, ticket.0) {
                if let Some(unused) = built {
                    free_on_walker(Arc::new(unused));
                }
                None
            } else if let Some(built) = built {
                let index = Arc::new(built);
                let evicted = slot.insert_project(Arc::clone(&index), Instant::now());
                Some((index, evicted))
            } else {
                None
            }
        };
        drop(walking);
        if let Some((index, evicted)) = outcome {
            for old in evicted {
                free_on_walker(old);
            }
            return readied(index, true);
        }
        retries += 1;
        if !retry || retries >= MAX_CANCELLED_WALK_RETRIES {
            return None;
        }
    }
}

fn current(inputs: &IndexInputs) -> Option<Arc<ProjectIndex>> {
    let now = Instant::now();
    let stale = {
        let mut slot = lock_index();
        let pos = slot
            .projects
            .iter()
            .position(|entry| &entry.index.inputs == inputs)?;
        if slot.is_stale(&slot.projects[pos], now) {
            Some(slot.projects.remove(pos).index)
        } else {
            let pos = slot
                .touch_project(&inputs.project_id, now)
                .expect("project exists");
            return Some(Arc::clone(&slot.projects[pos].index));
        }
    };
    if let Some(index) = stale {
        free_on_walker(index);
    }
    None
}

fn walk(inputs: &IndexInputs, stop: &Arc<AtomicBool>) -> Option<ProjectIndex> {
    let build = {
        let (inputs, stop) = (inputs.clone(), Arc::clone(stop));
        move |done: mpsc::SyncSender<Option<ProjectIndex>>| {
            let index = build_index(&inputs, &stop);
            let large = index
                .as_ref()
                .is_some_and(|idx| idx.heap_bytes() >= TRIM_FROM);
            let _ = done.send(index);
            large
        }
    };
    let (done, built) = mpsc::sync_channel(1);
    let taken = Arc::new(AtomicBool::new(false));
    let queued = {
        let (build, taken, done) = (build.clone(), Arc::clone(&taken), done.clone());
        on_walker(Box::new(move || {
            !taken.swap(true, Ordering::AcqRel) && build(done)
        }))
    };
    let mut fallback = Some(done);
    let fallback_at = Instant::now() + if queued { WALKER_WAIT } else { Duration::ZERO };
    loop {
        match built.recv_timeout(WAIT_CHECK) {
            Ok(Some(index)) => {
                return (!stop.load(Ordering::Acquire)).then_some(index);
            }
            Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => return None,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if stop.load(Ordering::Acquire) {
            return None;
        }
        if fallback.is_some() && taken.load(Ordering::Acquire) {
            fallback = None;
        } else if Instant::now() >= fallback_at && !taken.swap(true, Ordering::AcqRel) {
            let (build, done) = (build.clone(), fallback.take()?);
            let spawned = std::thread::Builder::new()
                .name("quick-open-walk-fallback".into())
                .spawn(move || {
                    build(done);
                });
            if spawned.is_err() {
                return build_index(inputs, stop);
            }
        }
    }
}

fn build_index(inputs: &IndexInputs, stop: &AtomicBool) -> Option<ProjectIndex> {
    build_index_within(inputs, MAX_INDEXED_FILES, stop)
}

fn build_index_within(
    inputs: &IndexInputs,
    limit: usize,
    stop: &AtomicBool,
) -> Option<ProjectIndex> {
    let excluded = PathGlobs::new(&inputs.files_exclude);
    let count = inputs.roots.len();
    let mut used = 0;
    let mut roots = Vec::with_capacity(count);
    let shared_cache = dir_cache::shared();
    for (position, (root_id, root)) in inputs.roots.iter().enumerate() {
        if stop.load(Ordering::Acquire) {
            return None;
        }
        let cache_key = RootCacheKey::new(&inputs.project_id, root_id);
        let (cached_rules, walk_cache) = match root_identity_path(root) {
            Ok(root_identity) => {
                let (rules, ignore_gen) = shared_cache.rules_for_root(
                    &cache_key,
                    root,
                    root_identity,
                    inputs.use_ignore_files,
                    inputs.global_excludes.as_deref(),
                );
                (
                    Some(rules),
                    Some(WalkCache {
                        cache: shared_cache,
                        key: cache_key,
                        root_identity,
                        ignore_gen,
                    }),
                )
            }
            Err(_) => (None, None),
        };
        let fallback_rules = cached_rules.is_none().then(|| {
            IgnoreRules::load(
                root,
                inputs.use_ignore_files,
                inputs.global_excludes.as_deref(),
            )
        });
        let rules: &IgnoreRules = cached_rules
            .as_deref()
            .or(fallback_rules.as_ref())
            .expect("ignore rules");
        let walked = Walk {
            rules,
            excluded: &excluded,
            stop,
            room: (limit - used) / (count - position),
            expect: (0, 0),
            cache: walk_cache,
        }
        .run(root)?;
        used += walked.arena.len();
        roots.push(IndexedRoot {
            root_id: root_id.clone(),
            arena: Arc::new(walked.arena),
            truncated: walked.truncated,
        });
    }
    (!stop.load(Ordering::Acquire)).then(|| ProjectIndex {
        inputs: inputs.clone(),
        roots,
    })
}
