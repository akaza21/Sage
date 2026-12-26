use std::{
    fs::File,
    time::{Duration, Instant},
};

use sage_process::error::LaunchError;

use super::{
    ManifestGuard, TreeCapacityLease,
    native_tree::NativeTree,
    stderr::StderrDrain,
    supervisor::{LaunchSpec, ZeroProcessToken},
    tree::{RunningTree, cleanup_deadline},
};

#[must_use = "launch failure owns either zero-process proof or recovery authority"]
pub enum LaunchFailure {
    ZeroProcess {
        error: LaunchError,
        token: ZeroProcessToken,
    },
    ConvergenceUnknown {
        error: LaunchError,
        recovery: Box<LaunchRecovery>,
    },
}

impl LaunchFailure {
    pub(super) fn before_spawn(
        error: LaunchError,
        lease: TreeCapacityLease,
        spec: &LaunchSpec,
    ) -> Self {
        let recovery = LaunchRecovery {
            lease,
            runtime_epoch: spec.runtime_epoch,
            started: None,
        };
        recovery.fail(error, LaunchError::ContainmentFailure)
    }

    pub(super) fn after_spawn(
        error: LaunchError,
        lease: TreeCapacityLease,
        spec: &LaunchSpec,
        root: NativeTree,
        stderr: Option<StderrDrain>,
    ) -> Self {
        let recovery = LaunchRecovery {
            lease,
            runtime_epoch: spec.runtime_epoch,
            started: Some(StartedTree {
                root,
                stderr,
                within: Duration::from_millis(spec.deadlines.spawn_ms),
                latest: spec.absolute_cleanup_deadline,
            }),
        };
        recovery.fail(error, error)
    }

    pub fn error(&self) -> LaunchError {
        match self {
            Self::ZeroProcess { error, .. } | Self::ConvergenceUnknown { error, .. } => *error,
        }
    }

    pub fn into_zero_process(self) -> Result<ZeroProcessToken, Self> {
        match self {
            Self::ZeroProcess { token, .. } => Ok(token),
            unknown => Err(unknown),
        }
    }

    pub fn into_recovery(self) -> Result<(LaunchError, LaunchRecovery), Self> {
        match self {
            Self::ConvergenceUnknown { error, recovery } => Ok((error, *recovery)),
            zero => Err(zero),
        }
    }
}

impl std::fmt::Debug for LaunchFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct(match self {
                Self::ZeroProcess { .. } => "ZeroProcessLaunchFailure",
                Self::ConvergenceUnknown { .. } => "ConvergenceUnknownLaunchFailure",
            })
            .field("error", &self.error())
            .finish_non_exhaustive()
    }
}

#[must_use = "dropping unresolved launch recovery keeps capacity fail-closed"]
pub struct LaunchRecovery {
    lease: TreeCapacityLease,
    runtime_epoch: u64,
    started: Option<StartedTree>,
}

struct StartedTree {
    root: NativeTree,
    stderr: Option<StderrDrain>,
    within: Duration,
    latest: Option<Instant>,
}

impl LaunchRecovery {
    pub fn retry_zero(mut self) -> Result<ZeroProcessToken, Box<Self>> {
        let released = match &self.started {
            None => self.lease.release_prelaunch_after_zero(),
            Some(started) => started
                .reap()
                .and_then(|()| self.lease.release_active_after_zero()),
        };
        match released {
            Ok(()) => Ok(ZeroProcessToken::new(self.runtime_epoch)),
            Err(_) => Err(Box::new(self)),
        }
    }

    fn fail(self, error: LaunchError, unproven: LaunchError) -> LaunchFailure {
        match self.retry_zero() {
            Ok(token) => LaunchFailure::ZeroProcess { error, token },
            Err(recovery) => LaunchFailure::ConvergenceUnknown {
                error: unproven,
                recovery,
            },
        }
    }
}

impl StartedTree {
    fn reap(&self) -> Result<(), LaunchError> {
        let deadline = cleanup_deadline(self.within, self.latest);
        self.root.reap(deadline)?;
        self.stderr
            .as_ref()
            .map_or(Ok(()), |stderr| stderr.wait_until(deadline))
    }
}

/// A root that exists but has not run yet. The manifest stays pinned until the
/// root is resumed.
pub(super) struct Created {
    pub(super) root: NativeTree,
    pub(super) stdio: [File; 3],
    pub(super) _manifest: Option<ManifestGuard>,
}

/// Runs a root that was created but has not run yet: contained and verified
/// first, resumed last. A step that fails ends it again.
pub(super) fn run_created(
    spec: &LaunchSpec,
    mut lease: TreeCapacityLease,
    created: Created,
) -> Result<RunningTree, LaunchFailure> {
    lease.activate();
    let Created {
        mut root,
        stdio: [stdin, stdout, stderr],
        _manifest,
    } = created;
    let mut drain = None;
    let started = root.contain(spec).and_then(|()| {
        drain = Some(StderrDrain::spawn(stderr)?);
        root.resume()
    });
    match (started.err(), drain) {
        (None, Some(drain)) => Ok(RunningTree::new(stdin, stdout, spec, lease, root, drain)),
        (error, stderr) => {
            let error = error.unwrap_or(LaunchError::ContainmentFailure);
            Err(LaunchFailure::after_spawn(error, lease, spec, root, stderr))
        }
    }
}
