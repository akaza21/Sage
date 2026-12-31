//! Type-erased, byte-bounded shared diff patch cache owned by `BackendRuntime` (`#1433`).
//!
//! Stores immutable `Arc<dyn Any + Send + Sync>` payloads (such as `PreparedPatch`) so
//! `runtime` never imports `crate::editor` (preserving strict acyclic module boundaries)
//! while Agent right pane and Editor Diff tabs share prepared hunks across switches.

use std::any::Any;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use sage_core::sync::lock;
use sage_domain::resource::ResourceRef;
use sage_git::diff::GitDiffScope;
use sage_host_protocol::id::HostId;
use sage_resource_monitor::{OwnerMemoryStat, OwnerRetentionClass};

pub const MAX_DIFF_CACHE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_DIFF_CACHE_ENTRIES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiffCacheScope {
    WorkingTree,
    Staged,
    Unstaged,
    Commit(String),
    SinceBase { base: String, head: String },
    File(PathBuf),
}

impl DiffCacheScope {
    pub fn from_git(scope: Option<&GitDiffScope>) -> Self {
        match scope {
            None => Self::WorkingTree,
            Some(GitDiffScope::Staged) => Self::Staged,
            Some(GitDiffScope::Unstaged) => Self::Unstaged,
            Some(GitDiffScope::Commit(oid)) => Self::Commit(oid.clone()),
            Some(GitDiffScope::SinceBase { base, head }) => Self::SinceBase {
                base: base.clone(),
                head: head.clone(),
            },
            Some(GitDiffScope::File(path)) => Self::File(path.clone()),
        }
    }

    pub fn is_immutable_revision(&self) -> bool {
        matches!(self, Self::Commit(_) | Self::SinceBase { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiffVersionStamp {
    pub git_revision: u64,
    pub editor_save_revision: u64,
    pub chat_scope: Option<(String, Option<String>)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiffCacheKey {
    pub host: HostId,
    pub project_id: String,
    pub resource: ResourceRef,
    pub scope: DiffCacheScope,
    pub whole_file: bool,
    pub version: DiffVersionStamp,
}

struct CachedPatchEntry {
    key: DiffCacheKey,
    value: Arc<dyn Any + Send + Sync>,
    byte_size: usize,
}

#[derive(Default)]
struct DiffCacheInner {
    entries: VecDeque<CachedPatchEntry>,
    total_bytes: usize,
}

impl DiffCacheInner {
    fn evict_to_budget(&mut self) {
        while self.entries.len() > MAX_DIFF_CACHE_ENTRIES || self.total_bytes > MAX_DIFF_CACHE_BYTES
        {
            let Some(removed) = self.entries.pop_front() else {
                self.total_bytes = 0;
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(removed.byte_size);
        }
    }

    fn retain(&mut self, mut keep: impl FnMut(&CachedPatchEntry) -> bool) {
        let mut next_bytes = 0usize;
        self.entries.retain(|entry| {
            let kept = keep(entry);
            if kept {
                next_bytes = next_bytes.saturating_add(entry.byte_size);
            }
            kept
        });
        self.total_bytes = next_bytes;
    }
}

/// Byte-bounded LRU cache for prepared diff patches shared across Agent and Editor (`#1433`).
#[derive(Default)]
pub struct SharedDiffCache {
    inner: Mutex<DiffCacheInner>,
}

impl SharedDiffCache {
    pub fn get<T: Any + Send + Sync + 'static>(&self, key: &DiffCacheKey) -> Option<Arc<T>> {
        let mut guard = lock(&self.inner);
        let pos = guard.entries.iter().position(|e| &e.key == key)?;
        let entry = guard.entries.remove(pos)?;
        let typed = Arc::clone(&entry.value).downcast::<T>().ok();
        guard.entries.push_back(entry);
        typed
    }

    pub fn insert<T: Any + Send + Sync + 'static>(
        &self,
        key: DiffCacheKey,
        value: Arc<T>,
        byte_size: usize,
    ) {
        if byte_size > MAX_DIFF_CACHE_BYTES {
            return;
        }
        let erased: Arc<dyn Any + Send + Sync> = value;
        let mut guard = lock(&self.inner);
        if let Some(pos) = guard.entries.iter().position(|e| e.key == key)
            && let Some(prev) = guard.entries.remove(pos)
        {
            guard.total_bytes = guard.total_bytes.saturating_sub(prev.byte_size);
        }
        guard.total_bytes = guard.total_bytes.saturating_add(byte_size);
        guard.entries.push_back(CachedPatchEntry {
            key,
            value: erased,
            byte_size,
        });
        guard.evict_to_budget();
    }

    pub fn invalidate_project(&self, host: HostId, project_id: &str) {
        lock(&self.inner).retain(|entry| {
            entry.key.host != host
                || entry.key.project_id != project_id
                || entry.key.scope.is_immutable_revision()
        });
    }

    pub fn invalidate_resource(&self, host: HostId, project_id: &str, resource: &ResourceRef) {
        lock(&self.inner).retain(|entry| {
            entry.key.host != host
                || entry.key.project_id != project_id
                || &entry.key.resource != resource
                || entry.key.scope.is_immutable_revision()
        });
    }

    pub fn invalidate_host(&self, host: HostId) {
        lock(&self.inner).retain(|entry| entry.key.host != host);
    }

    pub fn trim_on_sleep(&self) {
        self.release_unused();
    }

    pub fn release_unused(&self) {
        lock(&self.inner).retain(|entry| Arc::strong_count(&entry.value) > 1);
    }

    pub fn cached_bytes(&self) -> usize {
        lock(&self.inner).total_bytes
    }

    pub fn len(&self) -> usize {
        lock(&self.inner).entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn owner_memory_stat(&self) -> OwnerMemoryStat {
        let guard = lock(&self.inner);
        OwnerMemoryStat {
            owner_key: "runtime.shared_diff_cache".to_owned(),
            class: OwnerRetentionClass::IntentionalWarmCache,
            live_bytes: guard.total_bytes as u64,
            live_count: guard.entries.len(),
            cap_bytes: Some(MAX_DIFF_CACHE_BYTES as u64),
            cap_count: Some(MAX_DIFF_CACHE_ENTRIES),
            active_jobs: 0,
            active_subscriptions: 0,
        }
    }
}
