use std::{
    collections::BTreeSet,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{dir_cache, file_walk::MAX_WORKSPACE_FILES};

use super::{arena::PathArena, walker::on_walker};

pub const MAX_CACHED_INDEX_PROJECTS: usize = 6;
pub const MAX_CACHED_INDEX_BYTES: usize = 64 * 1024 * 1024;
pub(super) const MAX_INDEXED_FILES: usize = MAX_WORKSPACE_FILES as usize;
pub(super) const TRIM_FROM: usize = 1 << 20;
pub(super) const DEFAULT_IDLE_EVICT_AFTER: Duration = Duration::from_secs(180);
pub(super) const PRESSURE_IDLE_EVICT_AFTER: Duration = Duration::from_secs(30);
pub(super) const UNWATCHED_TTL: Duration = Duration::from_secs(2);
const MAX_FORGOTTEN_PROJECTS: usize = 32;

pub(super) static INDEX: Mutex<Slot> = Mutex::new(Slot::new());

pub(super) fn lock_index() -> MutexGuard<'static, Slot> {
    sage_core::sync::lock(&INDEX)
}

pub(super) fn free_on_walker(index: Arc<ProjectIndex>) {
    on_walker(Box::new(move || {
        let large = index.heap_bytes() >= TRIM_FROM;
        drop(index);
        large
    }));
}

pub(super) fn invalidate_project_slot(project_id: &str) {
    dir_cache::invalidate_project(project_id);
    let mut slot = lock_index();
    slot.stop_walks(|id| id == project_id);
    let dropped = slot.take_project(project_id);
    drop(slot);
    if let Some(index) = dropped {
        free_on_walker(index);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexInputs {
    pub project_id: String,
    pub roots: Vec<(String, PathBuf)>,
    pub use_ignore_files: bool,
    pub files_exclude: Vec<String>,
    pub global_excludes: Option<PathBuf>,
}

pub(super) struct IndexedRoot {
    pub(super) root_id: String,
    pub(super) arena: Arc<PathArena>,
    pub(super) truncated: bool,
}

pub(super) struct ProjectIndex {
    pub(super) inputs: IndexInputs,
    pub(super) roots: Vec<IndexedRoot>,
}

impl ProjectIndex {
    pub(super) fn files(&self) -> usize {
        self.roots.iter().map(|root| root.arena.len()).sum()
    }

    pub(super) fn heap_bytes(&self) -> usize {
        self.roots.iter().map(|root| root.arena.heap_bytes()).sum()
    }

    pub(super) fn truncated(&self) -> bool {
        self.roots.iter().any(|root| root.truncated)
    }
}

pub(super) struct CachedProject {
    pub(super) index: Arc<ProjectIndex>,
    pub(super) built_at: Instant,
    pub(super) last_used: Instant,
}

pub(super) struct Slot {
    pub(super) projects: Vec<CachedProject>,
    pub(super) epoch: u64,
    pub(super) forgotten: Vec<(String, u64)>,
    pub(super) focus: Option<(String, u64)>,
    pub(super) walks: Vec<(String, Arc<AtomicBool>)>,
    pub(super) watched: BTreeSet<String>,
}

impl Slot {
    pub(super) const fn new() -> Self {
        Self {
            projects: Vec::new(),
            epoch: 0,
            forgotten: Vec::new(),
            focus: None,
            walks: Vec::new(),
            watched: BTreeSet::new(),
        }
    }

    pub(super) fn set_watched(&mut self, project_id: &str, watched: bool) {
        if watched {
            self.watched.insert(project_id.to_owned());
        } else {
            self.watched.remove(project_id);
        }
    }

    pub(super) fn is_stale(&self, entry: &CachedProject, now: Instant) -> bool {
        Self::is_stale_in(&self.watched, entry, now)
    }

    fn is_stale_in(watched: &BTreeSet<String>, entry: &CachedProject, now: Instant) -> bool {
        !watched.contains(&entry.index.inputs.project_id)
            && now.saturating_duration_since(entry.built_at) >= UNWATCHED_TTL
    }

    pub(super) fn forgotten_since(&self, project_id: &str, ticket_epoch: u64) -> bool {
        self.forgotten
            .iter()
            .any(|(id, epoch)| id == project_id && *epoch > ticket_epoch)
            || self
                .focus
                .as_ref()
                .is_some_and(|(id, epoch)| id != project_id && *epoch > ticket_epoch)
    }

    pub(super) fn note_forgotten(&mut self, project_id: &str) {
        self.epoch += 1;
        let epoch = self.epoch;
        match self.forgotten.iter_mut().find(|(id, _)| id == project_id) {
            Some(entry) => entry.1 = epoch,
            None => {
                if self.forgotten.len() >= MAX_FORGOTTEN_PROJECTS {
                    self.forgotten.remove(0);
                }
                self.forgotten.push((project_id.to_owned(), epoch));
            }
        }
    }

    pub(super) fn stop_walks(&self, which: impl Fn(&str) -> bool) {
        for (id, stop) in &self.walks {
            if which(id) {
                stop.store(true, Ordering::Release);
            }
        }
    }

    pub(super) fn take_project(&mut self, project_id: &str) -> Option<Arc<ProjectIndex>> {
        let position = self
            .projects
            .iter()
            .position(|entry| entry.index.inputs.project_id == project_id)?;
        Some(self.projects.remove(position).index)
    }

    pub(super) fn touch_project(&mut self, project_id: &str, now: Instant) -> Option<usize> {
        let position = self
            .projects
            .iter()
            .position(|entry| entry.index.inputs.project_id == project_id)?;
        let mut entry = self.projects.remove(position);
        entry.last_used = now;
        self.projects.push(entry);
        Some(self.projects.len() - 1)
    }

    pub(super) fn has_active_walk(&self, project_id: &str) -> bool {
        self.walks.iter().any(|(id, _)| id == project_id)
    }

    pub(super) fn find_project(&self, project_id: &str) -> Option<Arc<ProjectIndex>> {
        self.projects
            .iter()
            .find(|entry| entry.index.inputs.project_id == project_id)
            .map(|entry| Arc::clone(&entry.index))
    }

    pub(super) fn replace_if_same(
        &mut self,
        expected: &Arc<ProjectIndex>,
        updated: Arc<ProjectIndex>,
        now: Instant,
    ) -> Option<Vec<Arc<ProjectIndex>>> {
        let pos = self
            .projects
            .iter()
            .position(|entry| Arc::ptr_eq(&entry.index, expected))?;
        let old = std::mem::replace(&mut self.projects[pos].index, updated);
        self.projects[pos].built_at = now;
        self.projects[pos].last_used = now;
        let mut evicted = vec![old];
        evicted.extend(self.enforce_caps());
        Some(evicted)
    }

    pub(super) fn insert_project(
        &mut self,
        index: Arc<ProjectIndex>,
        now: Instant,
    ) -> Vec<Arc<ProjectIndex>> {
        let mut evicted = Vec::new();
        if let Some(old) = self.take_project(&index.inputs.project_id) {
            evicted.push(old);
        }
        self.projects.push(CachedProject {
            index,
            built_at: now,
            last_used: now,
        });
        evicted.extend(self.enforce_caps());
        evicted
    }

    pub(super) fn enforce_caps(&mut self) -> Vec<Arc<ProjectIndex>> {
        let mut evicted = Vec::new();
        let mut total_bytes: usize = self
            .projects
            .iter()
            .map(|entry| entry.index.heap_bytes())
            .sum();
        while self.projects.len() > MAX_CACHED_INDEX_PROJECTS
            || (self.projects.len() > 1 && total_bytes > MAX_CACHED_INDEX_BYTES)
        {
            let removed = self.projects.remove(0).index;
            total_bytes = total_bytes.saturating_sub(removed.heap_bytes());
            evicted.push(removed);
        }
        evicted
    }

    pub(super) fn evict_idle(
        &mut self,
        now: Instant,
        max_idle: Duration,
    ) -> Vec<Arc<ProjectIndex>> {
        let mut evicted = Vec::new();
        let mut kept = Vec::with_capacity(self.projects.len());
        let watched = &self.watched;
        for entry in self.projects.drain(..) {
            let idle = now.saturating_duration_since(entry.last_used) >= max_idle;
            if idle || Self::is_stale_in(watched, &entry, now) {
                evicted.push(entry.index);
            } else {
                kept.push(entry);
            }
        }
        self.projects = kept;
        evicted
    }
}
