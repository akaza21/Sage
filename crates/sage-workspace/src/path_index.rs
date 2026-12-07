pub mod arena;
mod build;
pub mod query;
mod score;
#[cfg(test)]
mod tests;

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, TryLockError,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use crate::{file_walk::MAX_WORKSPACE_FILES, ignore_rules::IgnoreRules, path_glob::PathGlobs};

use arena::PathArena;
use build::Walk;

const MAX_INDEXED_FILES: usize = MAX_WORKSPACE_FILES as usize;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexInputs {
    pub project_id: String,
    pub roots: Vec<(String, PathBuf)>,
    pub use_ignore_files: bool,
    pub files_exclude: Vec<String>,
    pub global_excludes: Option<PathBuf>,
}

struct IndexedRoot {
    root_id: String,
    arena: PathArena,
    truncated: bool,
}

struct ProjectIndex {
    inputs: IndexInputs,
    roots: Vec<IndexedRoot>,
    session: u64,
}

impl ProjectIndex {
    fn files(&self) -> usize {
        self.roots.iter().map(|root| root.arena.len()).sum()
    }

    fn heap_bytes(&self) -> usize {
        self.roots.iter().map(|root| root.arena.heap_bytes()).sum()
    }

    fn truncated(&self) -> bool {
        self.roots.iter().any(|root| root.truncated)
    }
}

struct Slot {
    index: Option<Arc<ProjectIndex>>,
    refreshing: bool,
    epoch: u64,
    forgotten: Vec<(String, u64)>,
    focus: Option<(String, u64)>,
    walks: Vec<(String, Arc<AtomicBool>)>,
}

impl Slot {
    fn forgotten_since(&self, project_id: &str, ticket: Ticket) -> bool {
        self.forgotten
            .iter()
            .any(|(id, epoch)| id == project_id && *epoch > ticket.0)
            || self
                .focus
                .as_ref()
                .is_some_and(|(id, epoch)| id != project_id && *epoch > ticket.0)
    }

    fn stop_walks(&self, which: impl Fn(&str) -> bool) {
        for (id, stop) in &self.walks {
            if which(id) {
                stop.store(true, Ordering::Release);
            }
        }
    }

    fn begin(&mut self, project_id: &str, refresh: bool) -> Walking {
        let stop = Arc::new(AtomicBool::new(false));
        self.walks.push((project_id.to_owned(), Arc::clone(&stop)));
        Walking { stop, refresh }
    }
}

struct Walking {
    stop: Arc<AtomicBool>,
    refresh: bool,
}

impl Walking {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

impl Drop for Walking {
    fn drop(&mut self) {
        let mut slot = lock(&INDEX);
        slot.walks
            .retain(|(_, stop)| !Arc::ptr_eq(stop, &self.stop));
        if self.refresh {
            slot.refreshing = false;
        }
    }
}

static INDEX: Mutex<Slot> = Mutex::new(Slot {
    index: None,
    refreshing: false,
    epoch: 0,
    forgotten: Vec::new(),
    focus: None,
    walks: Vec::new(),
});
static BUILDING: Mutex<()> = Mutex::new(());
static LATEST_GENERATION: AtomicU64 = AtomicU64::new(0);

const WALKER_WAIT: Duration = Duration::from_secs(2);
const WAIT_CHECK: Duration = Duration::from_millis(5);
const TRIM_FROM: usize = 1 << 20;
const MAX_QUEUED_WALKER_JOBS: usize = 16;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[derive(Clone, Copy)]
pub struct Ticket(u64);

pub fn ticket() -> Ticket {
    Ticket(lock(&INDEX).epoch)
}

pub fn forget_project(project_id: &str) {
    let mut slot = lock(&INDEX);
    slot.epoch += 1;
    let epoch = slot.epoch;
    match slot.forgotten.iter_mut().find(|(id, _)| id == project_id) {
        Some(entry) => entry.1 = epoch,
        None => slot.forgotten.push((project_id.to_owned(), epoch)),
    }
    slot.stop_walks(|id| id == project_id);
    let dropped = slot
        .index
        .take_if(|index| index.inputs.project_id == project_id);
    drop(slot);
    if let Some(index) = dropped {
        free_on_walker(index);
    }
}

pub fn focus_project(project_id: &str) {
    let mut slot = lock(&INDEX);
    slot.epoch += 1;
    slot.focus = Some((project_id.to_owned(), slot.epoch));
    slot.stop_walks(|id| id != project_id);
    let dropped = slot
        .index
        .take_if(|index| index.inputs.project_id != project_id);
    drop(slot);
    if let Some(index) = dropped {
        free_on_walker(index);
    }
}

fn claim_generation(generation: u64) -> bool {
    LATEST_GENERATION.fetch_max(generation, Ordering::AcqRel) <= generation
}

fn superseded(generation: u64) -> bool {
    LATEST_GENERATION.load(Ordering::Acquire) > generation
}

pub struct Readied {
    pub built: bool,
    pub refreshing: bool,
    pub took: Duration,
}

fn ready(
    inputs: &IndexInputs,
    session: u64,
    generation: u64,
    ticket: Ticket,
) -> Option<(Arc<ProjectIndex>, Readied)> {
    let started = Instant::now();
    let readied = |index, built, refreshing| {
        let took = started.elapsed();
        Some((
            index,
            Readied {
                built,
                refreshing,
                took,
            },
        ))
    };
    if let Some((index, refreshing)) = current(inputs, session) {
        return readied(index, false, refreshing);
    }
    let wanted =
        || !superseded(generation) && !lock(&INDEX).forgotten_since(&inputs.project_id, ticket);
    let _building = loop {
        match BUILDING.try_lock() {
            Ok(building) => break building,
            Err(TryLockError::Poisoned(poison)) => break poison.into_inner(),
            Err(TryLockError::WouldBlock) if wanted() => std::thread::sleep(WAIT_CHECK),
            Err(TryLockError::WouldBlock) => return None,
        }
    };
    if let Some((index, refreshing)) = current(inputs, session) {
        return readied(index, false, refreshing);
    }
    let (walking, old) = {
        let mut slot = lock(&INDEX);
        if slot.forgotten_since(&inputs.project_id, ticket) {
            return None;
        }
        slot.stop_walks(|_| true);
        (slot.begin(&inputs.project_id, false), slot.index.take())
    };
    if let Some(old) = old {
        free_on_walker(old);
    }
    let built = walk(inputs, session, &walking.stop);
    drop(walking);
    let index = Arc::new(built?);
    let mut slot = lock(&INDEX);
    if slot.forgotten_since(&inputs.project_id, ticket) {
        return None;
    }
    slot.index = Some(Arc::clone(&index));
    drop(slot);
    readied(index, true, false)
}

fn current(inputs: &IndexInputs, session: u64) -> Option<(Arc<ProjectIndex>, bool)> {
    let mut slot = lock(&INDEX);
    let index = slot.index.clone().filter(|index| &index.inputs == inputs)?;
    if index.session == session || slot.refreshing {
        return Some((index, slot.refreshing));
    }
    slot.refreshing = true;
    let walking = slot.begin(&inputs.project_id, true);
    drop(slot);
    let queued = refresh_in_background(Arc::clone(&index), session, walking);
    Some((index, queued))
}

fn refresh_in_background(current: Arc<ProjectIndex>, session: u64, walking: Walking) -> bool {
    on_walker(Box::new(move || {
        let inputs = current.inputs.clone();
        let fresh = build_index(&inputs, session, Some(&current), &walking.stop);
        drop(current);
        let large = fresh.heap_bytes() >= TRIM_FROM;
        let mut slot = lock(&INDEX);
        let replaced = if !walking.stopped()
            && slot
                .index
                .as_ref()
                .is_some_and(|index| index.inputs == inputs)
        {
            slot.index.replace(Arc::new(fresh))
        } else {
            None
        };
        drop(slot);
        drop(walking);
        drop(replaced);
        large
    }))
}

fn walk(inputs: &IndexInputs, session: u64, stop: &Arc<AtomicBool>) -> Option<ProjectIndex> {
    let build = {
        let (inputs, stop) = (inputs.clone(), Arc::clone(stop));
        move |done: mpsc::SyncSender<ProjectIndex>| {
            let index = build_index(&inputs, session, None, &stop);
            let large = index.heap_bytes() >= TRIM_FROM;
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
            Ok(index) => return Some(index),
            Err(mpsc::RecvTimeoutError::Disconnected) => return None,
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
                return Some(build_index(inputs, session, None, stop));
            }
        }
    }
}

fn free_on_walker(index: Arc<ProjectIndex>) {
    on_walker(Box::new(move || {
        let large = index.heap_bytes() >= TRIM_FROM;
        drop(index);
        large
    }));
}

type Job = Box<dyn FnOnce() -> bool + Send>;

fn release_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: `malloc_trim` takes no pointers; it only returns free pages
    // and may be called from any thread.
    unsafe {
        libc::malloc_trim(0);
    }
}

fn on_walker(job: Job) -> bool {
    static WALKER: Mutex<Option<mpsc::SyncSender<Job>>> = Mutex::new(None);
    let mut walker = lock(&WALKER);
    let job = match walker.as_ref() {
        Some(sender) => match sender.try_send(job) {
            Ok(()) => return true,
            Err(mpsc::TrySendError::Full(job)) => {
                drop(walker);
                drop(job);
                return false;
            }
            Err(mpsc::TrySendError::Disconnected(job)) => job,
        },
        None => job,
    };
    let (sender, jobs) = mpsc::sync_channel::<Job>(MAX_QUEUED_WALKER_JOBS);
    let started = std::thread::Builder::new()
        .name("quick-open-walk".into())
        .spawn(move || {
            for job in jobs {
                if job() {
                    release_freed_memory();
                }
            }
        });
    let rejected = match started {
        Ok(_) => sender.try_send(job).err().map(|error| match error {
            mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job) => job,
        }),
        Err(_) => Some(job),
    };
    if rejected.is_none() {
        *walker = Some(sender);
    }
    drop(walker);
    rejected.is_none()
}

fn build_index(
    inputs: &IndexInputs,
    session: u64,
    previous: Option<&ProjectIndex>,
    stop: &AtomicBool,
) -> ProjectIndex {
    build_index_within(inputs, session, previous, MAX_INDEXED_FILES, stop)
}

fn build_index_within(
    inputs: &IndexInputs,
    session: u64,
    previous: Option<&ProjectIndex>,
    limit: usize,
    stop: &AtomicBool,
) -> ProjectIndex {
    let excluded = PathGlobs::new(&inputs.files_exclude);
    let count = inputs.roots.len();
    let mut used = 0;
    let mut roots = Vec::with_capacity(count);
    for (position, (root_id, root)) in inputs.roots.iter().enumerate() {
        let rules = IgnoreRules::load(
            root,
            inputs.use_ignore_files,
            inputs.global_excludes.as_deref(),
        );
        let walked = Walk {
            rules: &rules,
            excluded: &excluded,
            stop,
            room: (limit - used) / (count - position),
            expect: previous
                .and_then(|index| index.roots.iter().find(|old| &old.root_id == root_id))
                .map_or((0, 0), |old| (old.arena.len(), old.arena.text_len())),
        }
        .run(root);
        used += walked.arena.len();
        roots.push(IndexedRoot {
            root_id: root_id.clone(),
            arena: walked.arena,
            truncated: walked.truncated,
        });
    }
    ProjectIndex {
        inputs: inputs.clone(),
        roots,
        session,
    }
}
