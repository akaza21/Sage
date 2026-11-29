use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};
use std::time::Instant;

use uuid::Uuid;

use crate::project_registry::ProjectRootAuthority;
use sage_core::limits::LIMITS;
use sage_process::error::LaunchError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryPointKind {
    NativeExecutable,
    #[cfg_attr(not(any(windows, test)), expect(dead_code, reason = "Windows-only"))]
    WindowsBatchLauncher,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RequiredContainment {
    EnforcedTree,
    TrustedCooperativeTree,
}

pub(crate) struct ArtifactExpectation {
    #[cfg_attr(not(any(windows, test)), expect(dead_code, reason = "Windows-only"))]
    pub(crate) artifact_id: Uuid,
    pub(crate) canonical_absolute_path: PathBuf,
    pub(crate) sha256: [u8; 32],
    pub(crate) byte_len: u64,
    #[cfg_attr(
        not(any(windows, debug_assertions, feature = "diagnostics")),
        expect(dead_code, reason = "only diagnostics report the process identity")
    )]
    pub(crate) entrypoint_kind: EntryPointKind,
    pub(crate) manifest: Option<super::manifest::ManifestExpectation>,
}

impl ArtifactExpectation {
    pub(crate) fn new(
        artifact_id: Uuid,
        canonical_absolute_path: PathBuf,
        sha256: [u8; 32],
        byte_len: u64,
    ) -> Result<Self, LaunchError> {
        validate_absolute_normalized(&canonical_absolute_path)?;
        Ok(Self {
            artifact_id,
            canonical_absolute_path,
            sha256,
            byte_len,
            entrypoint_kind: EntryPointKind::NativeExecutable,
            manifest: None,
        })
    }

    pub(crate) fn with_manifest(
        mut self,
        manifest: Option<super::manifest::ManifestExpectation>,
    ) -> Self {
        self.manifest = manifest;
        self
    }

    #[cfg_attr(not(any(windows, test)), expect(dead_code, reason = "Windows-only"))]
    pub(crate) fn windows_batch_launcher(
        artifact_id: Uuid,
        canonical_absolute_path: PathBuf,
        sha256: [u8; 32],
        byte_len: u64,
    ) -> Result<Self, LaunchError> {
        validate_absolute_normalized(&canonical_absolute_path)?;
        let extension = canonical_absolute_path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase);
        if !matches!(extension.as_deref(), Some("cmd" | "bat")) {
            return Err(LaunchError::InvalidAbsolutePath);
        }
        Ok(Self {
            artifact_id,
            canonical_absolute_path,
            sha256,
            byte_len,
            entrypoint_kind: EntryPointKind::WindowsBatchLauncher,
            manifest: None,
        })
    }
}

pub(crate) struct BoundedOsArgs(Vec<OsString>);

impl BoundedOsArgs {
    pub(crate) fn new(values: Vec<OsString>) -> Result<Self, LaunchError> {
        if values.len() as u64 > LIMITS.process.arguments {
            return Err(LaunchError::ArgumentLimit);
        }
        let mut total = 0_u64;
        for value in &values {
            let value = value.to_str().ok_or(LaunchError::InvalidArgument)?;
            if value.contains('\0') {
                return Err(LaunchError::InvalidArgument);
            }
            // Curated launch metadata originates as Unicode JSON. Freeze its
            // UTF-8 bytes before native conversion so identical manifests
            // have identical limits on Windows, macOS, and Linux. Native
            // argv storage remains mechanically bounded by this ceiling.
            let bytes = utf8_bytes(value);
            if bytes > LIMITS.process.argument_bytes_each {
                return Err(LaunchError::ArgumentLimit);
            }
            total = total.checked_add(bytes).ok_or(LaunchError::ArgumentLimit)?;
        }
        if total > LIMITS.process.argument_bytes_total {
            return Err(LaunchError::ArgumentLimit);
        }
        Ok(Self(values))
    }

    pub(crate) fn as_slice(&self) -> &[OsString] {
        &self.0
    }
}

pub(crate) struct BoundedEnvironment(Vec<(OsString, OsString)>);

impl BoundedEnvironment {
    pub(crate) fn new(values: Vec<(OsString, OsString)>) -> Result<Self, LaunchError> {
        if values.len() as u64 > LIMITS.process.environment_entries {
            return Err(LaunchError::EnvironmentLimit);
        }
        let mut total = 0_u64;
        let mut keys = HashSet::with_capacity(values.len());
        for (key, value) in &values {
            let key = key.to_str().ok_or(LaunchError::InvalidEnvironment)?;
            let value = value.to_str().ok_or(LaunchError::InvalidEnvironment)?;
            if key.is_empty() || key.contains('\0') || value.contains('\0') || key.contains('=') {
                return Err(LaunchError::InvalidEnvironment);
            }
            if !keys.insert(key.to_lowercase()) {
                return Err(LaunchError::InvalidEnvironment);
            }
            let key_bytes = utf8_bytes(key);
            let value_bytes = utf8_bytes(value);
            if key_bytes > LIMITS.process.environment_key_bytes
                || value_bytes > LIMITS.process.environment_value_bytes
            {
                return Err(LaunchError::EnvironmentLimit);
            }
            total = total
                .checked_add(key_bytes)
                .and_then(|sum| sum.checked_add(value_bytes))
                .ok_or(LaunchError::EnvironmentLimit)?;
        }
        if total > LIMITS.process.environment_bytes_total {
            return Err(LaunchError::EnvironmentLimit);
        }
        Ok(Self(values))
    }

    pub(crate) fn as_slice(&self) -> &[(OsString, OsString)] {
        &self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TreeLimits {
    pub(crate) descendants: u32,
    pub(crate) active_processes: u32,
}

impl TreeLimits {
    pub(crate) fn ade_0006a() -> Self {
        Self {
            descendants: u32::try_from(LIMITS.process.descendants_per_tree).unwrap_or(u32::MAX),
            active_processes: u32::try_from(LIMITS.process.windows_job_active_process_limit)
                .unwrap_or(u32::MAX),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ProcessDeadlines {
    pub(crate) spawn_ms: u64,
    pub(crate) terminate_ms: u64,
}

impl ProcessDeadlines {
    pub(crate) fn ade_0006a() -> Self {
        Self {
            spawn_ms: LIMITS.deadlines_ms.spawn,
            terminate_ms: LIMITS.deadlines_ms.tree_termination,
        }
    }
}

pub(crate) struct LaunchSpec {
    #[cfg_attr(not(any(windows, test)), expect(dead_code, reason = "Windows-only"))]
    pub(crate) binding_id: Uuid,
    pub(crate) runtime_epoch: u64,
    pub(crate) artifact: ArtifactExpectation,
    pub(crate) fixed_args: BoundedOsArgs,
    pub(crate) environment: BoundedEnvironment,
    pub(crate) project_root: ProjectRootAuthority,
    pub(crate) required_guarantee: RequiredContainment,
    pub(crate) limits: TreeLimits,
    pub(crate) deadlines: ProcessDeadlines,
    pub(crate) absolute_cleanup_deadline: Option<Instant>,
    #[cfg(all(test, windows))]
    pub(crate) test_after_artifact_verified: Option<Box<dyn Fn() + Send + Sync>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TreeExit {
    Exited { code: Option<i32> },
    Cancelled,
    Deadline,
    ProtocolFailure,
    ParentShutdown,
}

/// Sage's first termination request kept apart from the root's own exit.
/// Waits report the request so callers see Sage's intent; a root that had
/// already exited when Sage first asked keeps its native status here.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct TerminationRecord {
    requested: Option<TreeExit>,
    exited_first: Option<TreeExit>,
    /// Set by a graceful request: the root's stdin is closed and the tree is
    /// killed only if the root is still running at this instant.
    kill_at: Option<Instant>,
    /// A waiter has taken on killing the tree at `kill_at`.
    grace_claimed: bool,
}

impl TerminationRecord {
    /// Records the request like [`Self::request`] but leaves the root until
    /// `kill_at` to exit on its own. Only a first request starts a grace, and
    /// a later hard request ends it.
    pub(super) fn request_graceful(
        &mut self,
        reason: TreeExit,
        root_exit: impl FnOnce() -> Option<TreeExit>,
        kill_at: Instant,
    ) {
        if self.requested.is_none() {
            self.request(reason, root_exit);
            self.kill_at = Some(kill_at);
        }
    }

    /// Records a request that kills the tree now, ending any grace.
    pub(super) fn request_now(
        &mut self,
        reason: TreeExit,
        root_exit: impl FnOnce() -> Option<TreeExit>,
    ) {
        self.request(reason, root_exit);
        self.kill_at = None;
    }

    /// The pending grace's end, for exactly one waiter that waits at least
    /// that long; it kills the tree then if the root is still running. A
    /// shorter wait never ends the grace early.
    pub(super) fn claim_grace(&mut self, deadline: Instant) -> Option<Instant> {
        let kill_at = self.kill_at.filter(|kill_at| *kill_at <= deadline)?;
        if std::mem::replace(&mut self.grace_claimed, true) {
            return None;
        }
        Some(kill_at)
    }

    /// How long a wait for the tree must allow: a pending grace's end, then
    /// the native termination budget.
    pub(super) fn wait_deadline(&self, terminate: std::time::Duration) -> Instant {
        self.kill_at
            .map_or_else(Instant::now, |kill_at| kill_at.max(Instant::now()))
            + terminate
    }

    /// Records only the first request. `root_exit` is consulted then, and
    /// only then, for the root's exit if it has already happened.
    fn request(&mut self, reason: TreeExit, root_exit: impl FnOnce() -> Option<TreeExit>) {
        if self.requested.is_none() {
            self.exited_first = root_exit();
            self.requested = Some(reason);
        }
    }

    pub(super) fn requested(&self) -> Option<TreeExit> {
        self.requested
    }

    /// The root's own exit when no request preceded it. `root_exit` reads
    /// the current native status and is consulted only while Sage has not
    /// asked for termination.
    pub(super) fn exit_before_request(
        &self,
        root_exit: impl FnOnce() -> Option<TreeExit>,
    ) -> Option<TreeExit> {
        match self.requested {
            Some(_) => self.exited_first,
            None => root_exit(),
        }
    }
}

/// Linear evidence minted only after the native supervisor has observed zero
/// processes for the exact runtime epoch. It is intentionally neither Clone
/// nor constructible outside the process boundary.
#[derive(Debug)]
pub(crate) struct ZeroProcessToken {
    runtime_epoch: u64,
}

impl ZeroProcessToken {
    pub(super) fn new(runtime_epoch: u64) -> Self {
        Self { runtime_epoch }
    }

    pub(in crate::acp) fn shared_lease_detached(runtime_epoch: u64) -> Self {
        Self { runtime_epoch }
    }

    pub(in crate::acp) fn shared_last_lease_zero(
        lease_runtime_epoch: u64,
        _real_zero: Self,
    ) -> Self {
        Self {
            runtime_epoch: lease_runtime_epoch,
        }
    }

    pub(crate) fn runtime_epoch(&self) -> u64 {
        self.runtime_epoch
    }

    #[cfg(test)]
    pub(crate) fn for_test(runtime_epoch: u64) -> Self {
        Self { runtime_epoch }
    }
}

/// Small platform-neutral launch state used to prevent early or duplicate
/// zero-process proofs. Native resources remain owned by the platform layer.
pub(super) struct LaunchFailureTracker {
    runtime_epoch: u64,
    zero_confirmed: bool,
    token_minted: bool,
}

impl LaunchFailureTracker {
    pub(super) fn pre_spawn(runtime_epoch: u64) -> Self {
        Self {
            runtime_epoch,
            zero_confirmed: true,
            token_minted: false,
        }
    }

    #[cfg_attr(not(any(windows, test)), expect(dead_code, reason = "Windows-only"))]
    pub(super) fn child_created(runtime_epoch: u64) -> Self {
        Self {
            runtime_epoch,
            zero_confirmed: false,
            token_minted: false,
        }
    }

    pub(super) fn confirm_zero(&mut self) {
        self.zero_confirmed = true;
    }

    pub(super) fn finish_zero(
        &mut self,
        convergence: Result<(), LaunchError>,
    ) -> Result<ZeroProcessToken, LaunchError> {
        convergence?;
        self.confirm_zero();
        self.take_zero_token()
            .ok_or(LaunchError::ContainmentFailure)
    }

    pub(super) fn take_zero_token(&mut self) -> Option<ZeroProcessToken> {
        if !self.zero_confirmed || self.token_minted {
            return None;
        }
        self.token_minted = true;
        Some(ZeroProcessToken::new(self.runtime_epoch))
    }

    #[cfg_attr(not(windows), expect(dead_code, reason = "Windows-only"))]
    pub(super) fn runtime_epoch(&self) -> u64 {
        self.runtime_epoch
    }
}

pub(super) fn validate_absolute_normalized(path: &Path) -> Result<(), LaunchError> {
    if !path.is_absolute()
        || path.components().any(|part| match part {
            Component::CurDir | Component::ParentDir => true,
            // Windows verbatim paths intentionally disable ordinary
            // component normalization, so `.` and `..` may arrive as
            // Normal rather than CurDir/ParentDir.
            Component::Normal(value) => matches!(value.to_str(), Some(".") | Some("..")),
            Component::Prefix(_) | Component::RootDir => false,
        })
    {
        return Err(LaunchError::InvalidAbsolutePath);
    }
    Ok(())
}

fn utf8_bytes(value: &str) -> u64 {
    u64::try_from(value.len()).unwrap_or(u64::MAX)
}
