//! Verified remote `sage-host` helper probe cache and local helper SHA-256 cache (`#1413`).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind};
use sage_host_protocol::route::HostConnectError;
use sha2::{Digest, Sha256};

use crate::TransportError;

const MAX_LOCAL_HASH_ENTRIES: usize = 32;
const MAX_REMOTE_HELPER_ENTRIES: usize = 64;
pub const DEFAULT_REMOTE_HELPER_CACHE_TTL: Duration = Duration::from_secs(30 * 60);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RemoteHelperKey {
    pub route_key: String,
    pub expected_host_id: Option<HostInstanceId>,
    pub version: String,
    pub local_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedRemoteHelper {
    pub remote_path: String,
    pub os: RemoteOsKind,
    pub arch: RemoteArch,
    pub verified_at: Instant,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HelperCacheStats {
    pub local_hash_hits: u64,
    pub local_hash_misses: u64,
    pub remote_hits: u64,
    pub remote_misses: u64,
    pub invalidations: u64,
    pub cached_local_entries: usize,
    pub cached_remote_entries: usize,
}

#[derive(Clone, PartialEq, Eq)]
struct LocalFileFingerprint {
    path: PathBuf,
    len: u64,
    mtime: Option<SystemTime>,
}

struct CacheInner {
    local_hashes: VecDeque<(LocalFileFingerprint, String)>,
    remote_helpers: VecDeque<(RemoteHelperKey, VerifiedRemoteHelper)>,
    remote_ttl: Duration,
    stats: HelperCacheStats,
}

impl CacheInner {
    fn new(remote_ttl: Duration) -> Self {
        Self {
            local_hashes: VecDeque::new(),
            remote_helpers: VecDeque::new(),
            remote_ttl,
            stats: HelperCacheStats::default(),
        }
    }
}

pub struct HelperCache {
    inner: Mutex<CacheInner>,
}

impl Default for HelperCache {
    fn default() -> Self {
        Self::new()
    }
}

static GLOBAL_HELPER_CACHE: OnceLock<HelperCache> = OnceLock::new();

pub fn global_helper_cache() -> &'static HelperCache {
    GLOBAL_HELPER_CACHE.get_or_init(HelperCache::new)
}

impl HelperCache {
    pub fn new() -> Self {
        Self::with_ttl(DEFAULT_REMOTE_HELPER_CACHE_TTL)
    }

    pub fn with_ttl(remote_ttl: Duration) -> Self {
        Self {
            inner: Mutex::new(CacheInner::new(remote_ttl)),
        }
    }

    /// Computes or reuses the SHA-256 hex digest of a local helper binary, keyed by `(path, len, mtime)`.
    pub fn sha256_file(&self, path: &Path) -> Result<String, TransportError> {
        let meta = std::fs::metadata(path)?;
        let fp = LocalFileFingerprint {
            path: path.to_path_buf(),
            len: meta.len(),
            mtime: meta.modified().ok(),
        };
        {
            let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(pos) = guard.local_hashes.iter().position(|(k, _)| *k == fp) {
                let entry = guard.local_hashes.remove(pos).expect("position in bounds");
                let digest = entry.1.clone();
                guard.local_hashes.push_back(entry);
                guard.stats.local_hash_hits = guard.stats.local_hash_hits.saturating_add(1);
                return Ok(digest);
            }
        }
        let bytes = std::fs::read(path)?;
        let digest = sha256_hex_bytes(&bytes);
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.stats.local_hash_misses = guard.stats.local_hash_misses.saturating_add(1);
        guard.local_hashes.retain(|(k, _)| k.path != fp.path);
        guard.local_hashes.push_back((fp, digest.clone()));
        while guard.local_hashes.len() > MAX_LOCAL_HASH_ENTRIES {
            guard.local_hashes.pop_front();
        }
        Ok(digest)
    }

    pub fn get_verified_remote(&self, key: &RemoteHelperKey) -> Option<VerifiedRemoteHelper> {
        self.get_verified_remote_at(key, Instant::now())
    }

    pub fn get_verified_remote_at(
        &self,
        key: &RemoteHelperKey,
        now: Instant,
    ) -> Option<VerifiedRemoteHelper> {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let ttl = guard.remote_ttl;
        if let Some(pos) = guard.remote_helpers.iter().position(|(k, _)| k == key) {
            let entry = guard
                .remote_helpers
                .remove(pos)
                .expect("position in bounds");
            if now.saturating_duration_since(entry.1.verified_at) <= ttl {
                let value = entry.1.clone();
                guard.remote_helpers.push_back(entry);
                guard.stats.remote_hits = guard.stats.remote_hits.saturating_add(1);
                return Some(value);
            }
        }
        guard.stats.remote_misses = guard.stats.remote_misses.saturating_add(1);
        None
    }

    pub fn record_verified_remote(&self, key: RemoteHelperKey, helper: VerifiedRemoteHelper) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        guard.remote_helpers.retain(|(k, _)| k != &key);
        guard.remote_helpers.push_back((key, helper));
        while guard.remote_helpers.len() > MAX_REMOTE_HELPER_ENTRIES {
            guard.remote_helpers.pop_front();
        }
    }

    pub fn invalidate_route(&self, route_key: &str) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let before = guard.remote_helpers.len();
        guard
            .remote_helpers
            .retain(|(k, _)| k.route_key != route_key);
        if guard.remote_helpers.len() < before {
            guard.stats.invalidations = guard.stats.invalidations.saturating_add(1);
        }
    }

    pub fn invalidate_host(&self, host_id: HostInstanceId) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let before = guard.remote_helpers.len();
        guard
            .remote_helpers
            .retain(|(k, _)| k.expected_host_id != Some(host_id));
        if guard.remote_helpers.len() < before {
            guard.stats.invalidations = guard.stats.invalidations.saturating_add(1);
        }
    }

    pub fn invalidate_key(&self, key: &RemoteHelperKey) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let before = guard.remote_helpers.len();
        guard.remote_helpers.retain(|(k, _)| k != key);
        if guard.remote_helpers.len() < before {
            guard.stats.invalidations = guard.stats.invalidations.saturating_add(1);
        }
    }

    /// Strictly invalidates cached helper entries after identity, version, helper, auth, or launch errors.
    pub fn invalidate_on_error(
        &self,
        route_key: &str,
        host_id: Option<HostInstanceId>,
        err: &TransportError,
    ) {
        let should_invalidate = matches!(
            err,
            TransportError::HelperInTheWay(_)
                | TransportError::Bootstrap { .. }
                | TransportError::Ssh { .. }
                | TransportError::Io(_)
                | TransportError::Timeout
                | TransportError::Closed
                | TransportError::Rpc(
                    sage_host_protocol::rpc::HostRpcError::VersionMismatch { .. }
                )
                | TransportError::Connect(
                    HostConnectError::HostIdentityMismatch
                        | HostConnectError::BinaryVerifyFailed
                        | HostConnectError::AuthFailed
                        | HostConnectError::AuthExpired
                        | HostConnectError::HostKeyChanged { .. }
                        | HostConnectError::HelperInTheWay(_)
                )
        );
        if should_invalidate {
            self.invalidate_route(route_key);
            if let Some(id) = host_id {
                self.invalidate_host(id);
            }
        }
    }

    pub fn clear(&self) {
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if !guard.remote_helpers.is_empty() || !guard.local_hashes.is_empty() {
            guard.stats.invalidations = guard.stats.invalidations.saturating_add(1);
        }
        guard.remote_helpers.clear();
        guard.local_hashes.clear();
    }

    pub fn stats(&self) -> HelperCacheStats {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        HelperCacheStats {
            cached_local_entries: guard.local_hashes.len(),
            cached_remote_entries: guard.remote_helpers.len(),
            ..guard.stats
        }
    }
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let digest: [u8; 32] = Sha256::digest(bytes).into();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}
