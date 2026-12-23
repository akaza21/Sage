use std::{
    path::Path,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{
    process::Child,
    sync::{OwnedSemaphorePermit, Semaphore},
    time::{Instant, sleep, timeout},
};

use sage_core::error::{AppError, AppResult, GitContainmentState};
use sage_process::process_tree::wait_until_empty;

#[cfg(any(test, feature = "test-support"))]
use super::test_support::{ForegroundObservation, ReaperTestControl, ReaperWaitMode};
use super::{GitChild, GitOutput, GitRootAuthority, PostSpawnFailure, ProcessTree, ReaderTasks};

mod left_lock;
mod reaper;

use left_lock::LeftLock;
use reaper::handoff_reaper;

const GIT_REAPER_CAPACITY: usize = 8;
/// Background Git reads (status/polling) can hold at most 6 of the 8 slots so
/// 2 slots stay immediately available for user-initiated diffs and mutations.
const GIT_BACKGROUND_CAPACITY: usize = GIT_REAPER_CAPACITY - 2;
const GIT_REAPER_ATTEMPTS: usize = 40;
const REAPER_WAIT_TIMEOUT: Duration = Duration::from_millis(100);
const REAPER_RETRY_DELAY: Duration = Duration::from_millis(25);
#[cfg(any(test, feature = "test-support"))]
const TEST_RELEASE_GATE_TIMEOUT: Duration = sage_test_support::test_wait::HANG_GUARD;

pub(super) struct ContainmentRegistry {
    abandoning: AtomicBool,
    reaper_capacity: Arc<Semaphore>,
    background_capacity: Arc<Semaphore>,
    unconfirmed_exits: AtomicUsize,
    uncertain_terminations: AtomicUsize,
    active_reapers: AtomicUsize,
    quarantined: Mutex<Vec<QuarantinedGitProcess>>,
}

pub(super) struct ReaperLease {
    _reaper: OwnedSemaphorePermit,
    _background: Option<OwnedSemaphorePermit>,
}

struct QuarantinedGitProcess {
    child: Child,
    tree: ProcessTree,
    readers: ReaderTasks,
    _reaper_lease: ReaperLease,
    exit_charge: ExitCharge,
    _root_authority: Option<GitRootAuthority>,
}

impl QuarantinedGitProcess {
    fn has_settled(&mut self) -> bool {
        let exited = self.child.id().is_none() || matches!(self.child.try_wait(), Ok(Some(_)));
        if exited {
            self.tree.mark_root_reaped();
        }
        exited && self.tree.is_empty() && self.readers.have_finished()
    }

    fn terminate(&mut self) {
        if self.child.id().is_none() {
            self.tree.mark_root_reaped();
        }
        let _ = self.tree.terminate();
        let _ = self.child.start_kill();
    }

    /// Closes the job and the root handles before reporting the exit, so a
    /// confirmed exit means nothing here is still held.
    fn confirm_exit(self) {
        self.tree.close();
        drop(self._root_authority);
        self.exit_charge.confirm();
    }
}

struct ExitCharge {
    registry: Arc<ContainmentRegistry>,
    uncertain_termination: bool,
    left_lock: LeftLock,
}

struct ActiveReaper {
    registry: Arc<ContainmentRegistry>,
}

impl ContainmentRegistry {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            abandoning: AtomicBool::new(false),
            reaper_capacity: Arc::new(Semaphore::new(GIT_REAPER_CAPACITY)),
            background_capacity: Arc::new(Semaphore::new(GIT_BACKGROUND_CAPACITY)),
            unconfirmed_exits: AtomicUsize::new(0),
            uncertain_terminations: AtomicUsize::new(0),
            active_reapers: AtomicUsize::new(0),
            quarantined: Mutex::new(Vec::with_capacity(GIT_REAPER_CAPACITY)),
        })
    }

    fn charge(self: &Arc<Self>, termination_proven: bool, left_lock: LeftLock) -> ExitCharge {
        self.unconfirmed_exits.fetch_add(1, Ordering::SeqCst);
        if !termination_proven {
            self.uncertain_terminations.fetch_add(1, Ordering::SeqCst);
        }
        ExitCharge {
            registry: Arc::clone(self),
            uncertain_termination: !termination_proven,
            left_lock,
        }
    }

    fn release_settled_owners(&self) {
        let mut owners = self
            .quarantined
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for owner in owners.extract_if(.., QuarantinedGitProcess::has_settled) {
            owner.confirm_exit();
        }
    }

    fn admission_state(&self) -> GitContainmentState {
        if self.uncertain_terminations.load(Ordering::SeqCst) == 0 {
            GitContainmentState::TerminatedUnreaped
        } else {
            GitContainmentState::PotentiallyRunning
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn isolated() -> Arc<Self> {
        Self::new()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn observation(&self) -> (usize, usize, usize, usize) {
        (
            self.unconfirmed_exits.load(Ordering::SeqCst),
            self.quarantined
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .len(),
            self.active_reapers.load(Ordering::SeqCst),
            self.reaper_capacity.available_permits(),
        )
    }
}

impl ExitCharge {
    fn confirm(self) {
        self.left_lock.remove();
        decrement(&self.registry.unconfirmed_exits);
        if self.uncertain_termination {
            decrement(&self.registry.uncertain_terminations);
        }
    }
}

impl ActiveReaper {
    fn new(registry: &Arc<ContainmentRegistry>) -> Self {
        registry.active_reapers.fetch_add(1, Ordering::SeqCst);
        Self {
            registry: Arc::clone(registry),
        }
    }
}

impl Drop for ActiveReaper {
    fn drop(&mut self) {
        decrement(&self.registry.active_reapers);
    }
}

pub(super) struct CleanupPolicy<'a> {
    pub(super) root: &'a Path,
    pub(super) reap_timeout: Option<Duration>,
    pub(super) visible_effect: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) reaper_control: Option<Arc<ReaperTestControl>>,
}

pub(super) async fn cleanup_failure(
    git: GitChild,
    mut readers: ReaderTasks,
    reaper_lease: ReaperLease,
    failure: PostSpawnFailure,
    policy: CleanupPolicy<'_>,
    registry: Arc<ContainmentRegistry>,
    root_authority: Option<GitRootAuthority>,
) -> AppResult<GitOutput> {
    let GitChild {
        root: mut child,
        tree,
    } = git;
    let cleanup_started = Instant::now();
    let root_already_reaped = failure.reaped || child.id().is_none();
    if root_already_reaped {
        tree.mark_root_reaped();
    }
    let left_lock = LeftLock::before_stopping(&tree, policy.root).await;
    let tree_terminated = tree.terminate();
    let actual_kill_succeeded =
        tree_terminated || (!root_already_reaped && child.start_kill().is_ok());
    #[cfg(any(test, feature = "test-support"))]
    let foreground = policy
        .reaper_control
        .as_ref()
        .map_or(ForegroundObservation::Actual, |control| control.foreground);
    #[cfg(not(any(test, feature = "test-support")))]
    let foreground_is_actual = true;
    #[cfg(any(test, feature = "test-support"))]
    let foreground_is_actual = foreground == ForegroundObservation::Actual;
    #[cfg(any(test, feature = "test-support"))]
    let kill_succeeded = match foreground {
        ForegroundObservation::Actual => actual_kill_succeeded,
        ForegroundObservation::KillSucceeded => true,
        ForegroundObservation::Unproven => false,
    };
    #[cfg(not(any(test, feature = "test-support")))]
    let kill_succeeded = actual_kill_succeeded;
    let already_reaped =
        foreground_is_actual && !kill_succeeded && matches!(child.try_wait(), Ok(Some(_)));
    let termination_proven = root_already_reaped || kill_succeeded || already_reaped;
    let root_reaped = root_already_reaped
        || already_reaped
        || (foreground_is_actual
            && match policy.reap_timeout {
                Some(deadline) => matches!(timeout(deadline, child.wait()).await, Ok(Ok(_))),
                None => false,
            });
    if root_reaped {
        tree.mark_root_reaped();
    }
    // The root's exit proves nothing about what it started: the tree must be
    // empty as well.
    let reaped = root_reaped
        && wait_until_empty(
            &tree,
            policy
                .reap_timeout
                .unwrap_or(Duration::ZERO)
                .saturating_sub(cleanup_started.elapsed()),
        )
        .await;
    let settled = reaped
        && readers
            .wait_for_eof(
                policy
                    .reap_timeout
                    .unwrap_or(Duration::ZERO)
                    .saturating_sub(cleanup_started.elapsed()),
            )
            .await;
    if settled {
        left_lock.remove();
        return Err(settled_failure(
            policy.visible_effect,
            format!(
                "{}; the Git process was terminated and reaped",
                failure.message
            ),
        ));
    }

    // A reaped proxy with open inherited streams still has an unconfirmed
    // backend. Keep both its reader ownership and mutation admission charged.
    // A terminated tree has no such backend: its termination stays proven.
    let termination_proven = termination_proven && (!reaped || tree_terminated);
    let state = if termination_proven {
        GitContainmentState::TerminatedUnreaped
    } else {
        GitContainmentState::PotentiallyRunning
    };
    let exit_charge = registry.charge(termination_proven, left_lock);
    handoff_reaper(
        GitChild { root: child, tree },
        readers,
        reaper_lease,
        exit_charge,
        #[cfg(any(test, feature = "test-support"))]
        policy.reaper_control,
        root_authority,
    );
    Err(containment(
        state,
        if reaped {
            format!(
                "{}; the Git root exited, but its inherited output streams have not settled",
                failure.message
            )
        } else if termination_proven {
            format!(
                "{}; Git termination is proven, but process exit is not confirmed",
                failure.message
            )
        } else {
            format!(
                "{}; Git termination and process exit could not be confirmed",
                failure.message
            )
        },
    ))
}

fn settled_failure(visible_effect: bool, message: String) -> AppError {
    if visible_effect {
        AppError::GitEffectUnknown(message)
    } else {
        AppError::Git(message)
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(super) async fn reserve_reaper_owner(
    registry: Arc<ContainmentRegistry>,
    admission_timeout: Duration,
) -> AppResult<ReaperLease> {
    reserve_reaper_owner_with_priority(registry, admission_timeout, true).await
}

pub(super) async fn reserve_reaper_owner_with_priority(
    registry: Arc<ContainmentRegistry>,
    admission_timeout: Duration,
    high_priority: bool,
) -> AppResult<ReaperLease> {
    let deadline = Instant::now() + admission_timeout;
    let background = if high_priority {
        None
    } else {
        Some(acquire_slot(&registry, &registry.background_capacity, deadline).await?)
    };
    let reaper = acquire_slot(&registry, &registry.reaper_capacity, deadline).await?;
    Ok(ReaperLease {
        _reaper: reaper,
        _background: background,
    })
}

async fn acquire_slot(
    registry: &ContainmentRegistry,
    slots: &Arc<Semaphore>,
    deadline: Instant,
) -> AppResult<OwnedSemaphorePermit> {
    let mut slot = std::pin::pin!(Arc::clone(slots).acquire_owned());
    loop {
        registry.release_settled_owners();
        let remaining = deadline.saturating_duration_since(Instant::now());
        match timeout(remaining.min(REAPER_WAIT_TIMEOUT), slot.as_mut()).await {
            Ok(slot) => {
                return slot
                    .map_err(|_| AppError::Git("the bounded Git reaper is unavailable".into()));
            }
            Err(_) if Instant::now() >= deadline => {
                return Err(AppError::ResourceLimit(
                    "the bounded Git reaper is at capacity".into(),
                ));
            }
            Err(_) => {}
        }
    }
}

pub(super) fn git_containment() -> Arc<ContainmentRegistry> {
    static GIT_CONTAINMENT: OnceLock<Arc<ContainmentRegistry>> = OnceLock::new();
    GIT_CONTAINMENT
        .get_or_init(ContainmentRegistry::new)
        .clone()
}

/// Final host teardown only: retain no quarantined owners after making one
/// last kill attempt. Live owners keep their Jobs until host handle closure;
/// reapers that finish concurrently see `abandoning` instead of quarantining.
pub fn abandon_cleanup_on_exit() {
    abandon(&git_containment());
}

fn abandon(registry: &ContainmentRegistry) {
    registry.abandoning.store(true, Ordering::Release);
    registry.background_capacity.close();
    registry.reaper_capacity.close();
    let mut owners = registry
        .quarantined
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for mut owner in owners.drain(..) {
        owner.terminate();
        let _ = owner.child.try_wait();
        // Dropping the tree closes its owned kill-on-close Job on Windows;
        // dropping readers aborts only this process's bounded pipe tasks.
    }
}

pub(super) async fn await_mutation_admission(
    registry: &ContainmentRegistry,
    admission_timeout: Duration,
) -> AppResult<()> {
    timeout(admission_timeout, async {
        loop {
            registry.release_settled_owners();
            if registry.unconfirmed_exits.load(Ordering::SeqCst) == 0 {
                return;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .map_err(|_| {
        containment(
            registry.admission_state(),
            "a prior Git process exit is still unconfirmed",
        )
    })
}

fn containment(state: GitContainmentState, message: impl Into<String>) -> AppError {
    AppError::GitContainment {
        state,
        message: message.into(),
    }
}

fn decrement(counter: &AtomicUsize) {
    counter
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |value| {
            value.checked_sub(1)
        })
        .expect("Git containment counters cannot underflow");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_teardown_releases_owned_quarantine_and_refuses_further_git() {
        sage_test_support::test_wait::guarded("final Git teardown", async {
            let harness = crate::process::GitProcessTestHarness::new();
            let (policy, reaper) = harness.exhausting_reaper_policy(crate::budget::READ);
            let registry = policy.containment_registry.clone().unwrap();
            let root = sage_test_support::test_paths::temp_dir();
            let result = crate::process::run(&root, &["--version"], 1024, policy).await;
            assert!(matches!(result, Err(AppError::GitContainment { .. })));
            reaper
                .wait_for_quarantine(sage_test_support::test_wait::HANG_GUARD)
                .await
                .unwrap();
            assert_eq!(harness.observation().quarantined_owners, 1);

            let mut unrelated = crate::process::fixture_git()
                .args(["hash-object", "--stdin"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap();
            abandon(&registry);
            let unrelated_alive = unrelated.try_wait().unwrap().is_none();
            let _ = unrelated.kill();
            unrelated.wait().unwrap();
            assert!(unrelated_alive);
            assert_eq!(harness.observation().quarantined_owners, 0);
            assert!(
                harness
                    .probe_reaper_owner(Duration::from_millis(10))
                    .await
                    .is_err()
            );
        });
    }

    #[test]
    fn an_exit_seen_late_no_longer_blocks_changes_to_the_repository() {
        let harness = crate::process::GitProcessTestHarness::new();
        let root = sage_test_support::test_paths::temp_dir();
        let git = |policy| crate::process::run(&root, &["--version"], 1024, policy);
        let in_time = Duration::from_secs(2);
        sage_test_support::test_wait::guarded("a reaper that gave up", async {
            let (policy, reaper) = harness.exhausting_reaper_policy(crate::budget::READ);
            assert!(git(policy).await.is_err());
            reaper
                .wait_for_quarantine(sage_test_support::test_wait::HANG_GUARD)
                .await
                .unwrap();
            git(harness.mutation_policy(crate::budget::READ, in_time))
                .await
                .unwrap();
        });

        let closing = tokio::runtime::Runtime::new().unwrap();
        let (policy, reaper) = crate::process::GitProcessPolicy::terminated_unreaped_withheld_wait(
            crate::budget::READ,
        );
        assert!(closing.block_on(git(policy)).is_err());
        drop(closing);
        sage_test_support::test_wait::guarded("a reaper that was dropped", async {
            git(reaper.mutation_policy(crate::budget::READ, in_time))
                .await
                .unwrap();
        });
    }

    #[test]
    fn reaper_owner_capacity_accepts_exact_eight_rejects_plus_one_and_resets() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let registry = ContainmentRegistry::isolated();
            let mut first = Vec::new();
            for _ in 0..GIT_REAPER_CAPACITY {
                first.push(
                    reserve_reaper_owner(Arc::clone(&registry), Duration::from_millis(50))
                        .await
                        .unwrap(),
                );
            }
            assert_eq!(registry.reaper_capacity.available_permits(), 0);
            assert!(matches!(
                reserve_reaper_owner(Arc::clone(&registry), Duration::from_millis(10)).await,
                Err(AppError::ResourceLimit(_))
            ));

            drop(first);
            assert_eq!(
                registry.reaper_capacity.available_permits(),
                GIT_REAPER_CAPACITY
            );
            let mut second = Vec::new();
            for _ in 0..GIT_REAPER_CAPACITY {
                second.push(
                    reserve_reaper_owner(Arc::clone(&registry), Duration::from_millis(50))
                        .await
                        .unwrap(),
                );
            }
            assert!(matches!(
                reserve_reaper_owner(Arc::clone(&registry), Duration::from_millis(10)).await,
                Err(AppError::ResourceLimit(_))
            ));
            drop(second);
            assert_eq!(
                registry.reaper_capacity.available_permits(),
                GIT_REAPER_CAPACITY
            );
        });
    }

    #[test]
    fn user_priority_slots_remain_available_when_background_capacity_is_full() {
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            let registry = ContainmentRegistry::isolated();
            let mut background = Vec::new();
            for _ in 0..GIT_BACKGROUND_CAPACITY {
                background.push(
                    reserve_reaper_owner_with_priority(
                        Arc::clone(&registry),
                        Duration::from_millis(50),
                        false,
                    )
                    .await
                    .unwrap(),
                );
            }
            // A 7th background caller is held back so 2 slots stay free for user actions.
            assert!(matches!(
                reserve_reaper_owner_with_priority(
                    Arc::clone(&registry),
                    Duration::from_millis(10),
                    false,
                )
                .await,
                Err(AppError::ResourceLimit(_))
            ));
            // Two high-priority user callers (diff / stage) succeed immediately.
            let mut user = Vec::new();
            for _ in 0..(GIT_REAPER_CAPACITY - GIT_BACKGROUND_CAPACITY) {
                user.push(
                    reserve_reaper_owner_with_priority(
                        Arc::clone(&registry),
                        Duration::from_millis(50),
                        true,
                    )
                    .await
                    .unwrap(),
                );
            }
            assert_eq!(registry.reaper_capacity.available_permits(), 0);
            drop(user);
            drop(background);
            assert_eq!(
                registry.reaper_capacity.available_permits(),
                GIT_REAPER_CAPACITY
            );
        });
    }

    #[cfg(unix)]
    #[test]
    fn unix_timeout_after_root_reap_never_signals_reused_pgid() {
        use std::os::unix::process::CommandExt as _;
        use std::process::Stdio;
        use tokio::io::{AsyncBufReadExt, BufReader};

        sage_test_support::test_wait::guarded("unix timeout after root reap", async {
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.args([
                "-c",
                "setsid /bin/sleep 30 </dev/null 2>/dev/null & echo $!; exit 0",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
            let mut child = sage_process::spawn::spawn_suspended_tokio(&mut cmd).unwrap();
            let pgid = libc::pid_t::try_from(child.id().unwrap()).unwrap();
            let tree = ProcessTree::contain(&child).unwrap();
            let mut peer = std::process::Command::new("/bin/sleep")
                .arg("30")
                .process_group(pgid)
                .spawn()
                .unwrap();

            let mut stdout = BufReader::new(child.stdout.take().unwrap());
            let mut helper_line = String::new();
            stdout.read_line(&mut helper_line).await.unwrap();
            let helper_pid: libc::pid_t = helper_line.trim().parse().unwrap();
            // Root exits and is reaped while the detached setsid helper still holds stdout.
            let _ = child.wait().await;
            assert!(child.id().is_none());

            let readers = ReaderTasks {
                stdout: Some(tokio::spawn(crate::process::readers::read_bounded(
                    stdout.into_inner(),
                    1024,
                ))),
                stderr: None,
                failed: false,
            };
            let registry = ContainmentRegistry::isolated();
            let lease = reserve_reaper_owner(Arc::clone(&registry), Duration::from_secs(1))
                .await
                .unwrap();
            let res = cleanup_failure(
                GitChild { root: child, tree },
                readers,
                lease,
                PostSpawnFailure {
                    message: "the post-spawn Git deadline expired".into(),
                    reaped: false,
                },
                CleanupPolicy {
                    root: Path::new("."),
                    reap_timeout: Some(Duration::from_millis(50)),
                    visible_effect: false,
                    reaper_control: None,
                },
                Arc::clone(&registry),
                None,
            )
            .await;
            assert!(matches!(res, Err(AppError::GitContainment { .. })));
            sleep(Duration::from_millis(120)).await;
            assert!(
                peer.try_wait().unwrap().is_none(),
                "peer in reaped PGID must not be killed by cleanup_failure or handoff_reaper"
            );
            abandon(&registry);
            sleep(Duration::from_millis(20)).await;
            assert!(
                peer.try_wait().unwrap().is_none(),
                "peer in reaped PGID must not be killed by abandon"
            );
            // SAFETY: clean up the detached setsid helper spawned by this test.
            unsafe {
                libc::kill(helper_pid, libc::SIGKILL);
            }
            let _ = peer.kill();
            let _ = peer.wait();
        });
    }
}
