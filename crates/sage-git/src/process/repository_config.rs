//! Sage clears the global and system Git config, but Git still honours the
//! repository's own `config` and `config.worktree`. Several keys there name a
//! program Git runs: content filters, diff and merge drivers, transport
//! commands, credential helpers. A folder that ships its own `.git` directory
//! would otherwise run code as soon as Sage refreshes status, so Sage refuses
//! to run Git for a root whose repository config sets any of them. Sage's
//! Git never runs in a submodule repository (see `submodule_isolation`),
//! so submodule configs need no admission.
//!
//! The verdict is cached per root against a length and SHA-256 digest of
//! every file that decides which config Git reads. Each call re-reads those
//! few small files in-process and compares them, so steady-state polling
//! starts no process, and Git itself stays the only config parser.
//!
//! # Threat model
//!
//! This defends against untrusted repository content: a cloned, downloaded,
//! extracted or synced folder whose `.git` config tries to run commands when
//! Sage runs Git there. The admitted layouts are the root's own `.git`
//! directory, a separate git dir and a linked worktree (see [`layout`]).
//! Every `gitdir:` and `commondir` file is read the way Git reads it, and
//! every directory on the paths they name is fingerprinted by the identity of
//! what it reaches, links included, so retargeting a link invalidates the
//! cached verdict. Every cache hit re-checks all of them.
//!
//! A hostile process writing `.git/config` concurrently, between this check
//! and the spawn, is out of scope: it already runs with the user's full
//! privileges, and closing that window would need Git to read its config from
//! a validated snapshot. The next call sees the change, because watched files
//! are compared by their contents.
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use sage_core::error::{AppError, AppResult, RepositoryLayout};

use super::{GitOutput, GitProcessPolicy, GitRootAuthority, line_endings, parallel_limits};

mod cache;
mod discovery;
mod fingerprint;
mod layout;
mod paths;
mod policy;
mod probe;

pub(super) use layout::AdmittedRepository;
#[cfg(windows)]
pub(super) use layout::index_lock;

use discovery::{Location, discovery_path};
use fingerprint::{Fingerprint, mtime_nanos, watch};
pub(super) use paths::os_path;
use policy::{
    path_protection_keys, path_protection_refusal, refusal_message, transport_refusal_message,
};
use probe::Probe;

const GIT_DIR_NAME: &str = ".git";
const POINTER_FILES: [&str; 2] = ["commondir", "gitdir"];
const MAX_LOCATION_BYTES: usize = 64 * 1024;
const MAX_CONFIG_LIST_BYTES: usize = 1024 * 1024;
const ADMISSION_TTL: Duration = Duration::from_millis(500);

type WatchedEntry = (PathBuf, Fingerprint, Option<u128>);

pub(crate) enum AdmittedBoundary {
    Exact,
    Nested,
    NotRepository,
    #[cfg(any(test, feature = "test-support"))]
    Fallback,
}

pub(crate) async fn exact_boundary(root: &Path) -> AppResult<AdmittedBoundary> {
    match admit_inner(root, None).await {
        Ok((Some(repo), _)) => Ok(if repo.canonical_root() == root {
            AdmittedBoundary::Exact
        } else {
            AdmittedBoundary::Nested
        }),
        #[cfg(any(test, feature = "test-support"))]
        Ok((None, true)) => Ok(AdmittedBoundary::Fallback),
        Ok((None, _)) => Ok(AdmittedBoundary::NotRepository),
        Err(AppError::RepositoryOutsideRoot(RepositoryLayout::NestedRoot)) => {
            Ok(AdmittedBoundary::Nested)
        }
        Err(error) => Err(error),
    }
}

/// `None` when `root` is in no repository.
pub(super) async fn admit(
    root: &Path,
    authority: Option<&GitRootAuthority>,
) -> AppResult<Option<AdmittedRepository>> {
    admit_inner(root, authority).await.map(|(repo, _)| repo)
}

async fn admit_inner(
    root: &Path,
    authority: Option<&GitRootAuthority>,
) -> AppResult<(Option<AdmittedRepository>, bool)> {
    let slot = cache::admission_slot(root);
    // Holding the per-root lock makes concurrent first reads share one probe.
    let mut cached = tokio::select! {
        cached = slot.lock() => cached,
        () = super::cancellation::cancelled() => return Err(super::cancellation::error()),
    };
    if let Some((watched, full)) = cached.as_ref().map(|admission| {
        let full = admission
            .verified_at
            .is_none_or(|verified| verified.elapsed() >= ADMISSION_TTL);
        (Arc::clone(&admission.watched), full)
    }) {
        let current = if watched.is_empty() {
            true
        } else {
            tokio::task::spawn_blocking(move || is_watched_current(&watched, full))
                .await
                .unwrap_or(false)
        };
        if current {
            if full {
                let reprobe_repo = cached
                    .as_ref()
                    .filter(|admission| !admission.trusted && admission.refusal.is_none())
                    .and_then(|admission| admission.repository.as_ref())
                    .filter(|repo| cfg!(windows) && repo.wants_fsmonitor)
                    .map(|repo| {
                        let mut probe_repo = repo.clone();
                        probe_repo.allow_fsmonitor = false;
                        probe_repo
                    });
                let listening = if let Some(probe_repo) = reprobe_repo {
                    Some(
                        probe::fsmonitor_daemon_listening(root, authority, &probe_repo)
                            .await
                            .unwrap_or(false),
                    )
                } else {
                    None
                };
                if let Some(admission) = cached.as_mut() {
                    admission.verified_at = Some(Instant::now());
                    if let (Some(listening), Some(repo)) =
                        (listening, admission.repository.as_mut())
                    {
                        repo.allow_fsmonitor = listening;
                    }
                }
            }
            if let Some(admission) = cached.as_ref() {
                return Ok((admission.verdict()?, admission.trusted));
            }
        }
    }
    let Probe {
        admission,
        cacheable,
    } = Probe::run(root, authority).await?;
    let verdict = admission.verdict()?;
    cache::store(&mut cached, cacheable.then_some(admission));
    Ok((verdict, false))
}

pub(super) async fn reprobe_fsmonitor(
    root: &Path,
    authority: Option<&GitRootAuthority>,
) -> Option<AdmittedRepository> {
    if !cfg!(windows) {
        return None;
    }
    let slot = cache::admission_slot(root);
    let mut cached = tokio::select! {
        cached = slot.lock() => cached,
        () = super::cancellation::cancelled() => return None,
    };
    let probe_repo = cached
        .as_ref()
        .filter(|admission| !admission.trusted && admission.refusal.is_none())
        .and_then(|admission| admission.repository.as_ref())
        .filter(|repo| repo.wants_fsmonitor)
        .map(|repo| {
            let mut probe_repo = repo.clone();
            probe_repo.allow_fsmonitor = false;
            probe_repo
        })?;
    let listening = probe::fsmonitor_daemon_listening(root, authority, &probe_repo)
        .await
        .unwrap_or(false);
    if let Some(admission) = cached.as_mut() {
        admission.verified_at = Some(Instant::now());
        if let Some(repo) = admission.repository.as_mut() {
            repo.allow_fsmonitor = listening;
            return Some(repo.clone());
        }
    }
    None
}

/// Admits `root` without checking its config, for tests that use a repository
/// filter as a deterministic way to keep a Git process running.
#[cfg(any(test, feature = "test-support"))]
pub fn trust_for_test(root: &Path) {
    let root = root.canonicalize().expect("trusted test root exists");
    cache::trust(
        root,
        Admission {
            watched: Arc::from([]),
            refusal: None,
            repository: None,
            verified_at: None,
            trusted: true,
            accounted: 0,
        },
    );
}

struct Admission {
    watched: Arc<[WatchedEntry]>,
    refusal: Option<Refusal>,
    repository: Option<AdmittedRepository>,
    verified_at: Option<Instant>,
    trusted: bool,
    /// The bytes this verdict was counted at in the cache's budget.
    accounted: usize,
}

#[derive(Clone)]
enum Refusal {
    /// The public message naming the keys.
    Config(String),
    Layout(RepositoryLayout),
}

impl From<Refusal> for AppError {
    fn from(refusal: Refusal) -> Self {
        match refusal {
            Refusal::Config(message) => Self::UnsafeRepositoryConfig(message),
            Refusal::Layout(layout) => Self::RepositoryOutsideRoot(layout),
        }
    }
}

impl Admission {
    fn retained_bytes(&self) -> usize {
        self.watched
            .iter()
            .map(|(path, _, _)| path.as_os_str().len() + size_of::<WatchedEntry>())
            .sum()
    }

    fn verdict(&self) -> AppResult<Option<AdmittedRepository>> {
        match &self.refusal {
            Some(refusal) => Err(refusal.clone().into()),
            None => Ok(self.repository.clone()),
        }
    }
}

fn is_watched_current(watched: &[WatchedEntry], full: bool) -> bool {
    if !full {
        return watched
            .iter()
            .all(|(path, fingerprint, mtime)| fingerprint.quick_matches(path, *mtime));
    }
    watched
        .iter()
        .all(|(path, fingerprint, _)| Fingerprint::of(path) == *fingerprint)
}

fn into_watched(entries: Vec<(PathBuf, Fingerprint)>) -> Arc<[WatchedEntry]> {
    entries
        .into_iter()
        .map(|(path, fingerprint)| {
            let mtime = fingerprint
                .is_contents()
                .then(|| mtime_nanos(&path))
                .flatten();
            (path, fingerprint, mtime)
        })
        .collect()
}

#[cfg(test)]
mod tests;
