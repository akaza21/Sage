use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use tokio::{sync::Notify, time::timeout};

use sage_core::error::{AppError, AppResult};

use super::{
    GitProcessPolicy,
    containment::{self, ContainmentRegistry},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ForegroundObservation {
    Actual,
    KillSucceeded,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ReaperWaitMode {
    ReleaseGate,
    Exhaust,
}

pub(super) struct ReaperTestControl {
    pub(super) foreground: ForegroundObservation,
    pub(super) wait_mode: ReaperWaitMode,
    pub(super) release_wait: Notify,
    pub(super) completed: Notify,
    pub(super) wait_attempts: AtomicUsize,
}

impl ReaperTestControl {
    fn new(foreground: ForegroundObservation, wait_mode: ReaperWaitMode) -> Arc<Self> {
        Arc::new(Self {
            foreground,
            wait_mode,
            release_wait: Notify::new(),
            completed: Notify::new(),
            wait_attempts: AtomicUsize::new(0),
        })
    }

    fn release_wait(&self) {
        self.release_wait.notify_one();
    }

    async fn wait_for_completion(&self, deadline: Duration) -> AppResult<()> {
        timeout(deadline, self.completed.notified())
            .await
            .map_err(|_| AppError::Git("the injected Git reaper did not finish in time".into()))
    }

    fn wait_attempts(&self) -> usize {
        self.wait_attempts.load(Ordering::SeqCst)
    }
}

pub struct GitProcessTestHarness {
    registry: Arc<ContainmentRegistry>,
}

pub struct GitReaperTestHandle {
    registry: Arc<ContainmentRegistry>,
    control: Arc<ReaperTestControl>,
}

pub struct GitContainmentTestObservation {
    pub unconfirmed_exits: usize,
    pub quarantined_owners: usize,
    pub active_reapers: usize,
    pub available_reaper_permits: usize,
}

impl GitProcessPolicy {
    pub fn post_reap_failure(command_timeout: Duration) -> Self {
        Self {
            post_reap_failure: true,
            containment_registry: None,
            ..Self::mutation(command_timeout)
        }
    }

    pub fn post_spawn_failure(command_timeout: Duration) -> Self {
        Self {
            post_spawn_failure: true,
            containment_registry: None,
            ..Self::mutation(command_timeout)
        }
    }

    pub fn stdout_reader_failure(command_timeout: Duration) -> Self {
        Self {
            stdout_reader_failure: true,
            containment_registry: None,
            ..Self::mutation(command_timeout)
        }
    }

    pub fn terminated_unreaped_withheld_wait(
        command_timeout: Duration,
    ) -> (Self, GitReaperTestHandle) {
        GitProcessTestHarness::new().controlled_policy(
            command_timeout,
            ForegroundObservation::KillSucceeded,
            ReaperWaitMode::ReleaseGate,
        )
    }
}

impl Default for GitProcessTestHarness {
    fn default() -> Self {
        Self::new()
    }
}

impl GitProcessTestHarness {
    pub fn new() -> Self {
        Self {
            registry: ContainmentRegistry::isolated(),
        }
    }

    pub fn exhausting_reaper_policy(
        &self,
        command_timeout: Duration,
    ) -> (GitProcessPolicy, GitReaperTestHandle) {
        let (mut policy, handle) = self.controlled_policy(
            command_timeout,
            ForegroundObservation::KillSucceeded,
            ReaperWaitMode::Exhaust,
        );
        policy.mutation = false;
        policy.visible_effect = false;
        (policy, handle)
    }

    pub fn mutation_policy(
        &self,
        command_timeout: Duration,
        admission_timeout: Duration,
    ) -> GitProcessPolicy {
        GitProcessPolicy {
            admission_timeout,
            containment_registry: Some(Arc::clone(&self.registry)),
            ..GitProcessPolicy::mutation(command_timeout)
        }
    }

    pub fn observation(&self) -> GitContainmentTestObservation {
        let (unconfirmed_exits, quarantined_owners, active_reapers, available_reaper_permits) =
            self.registry.observation();
        GitContainmentTestObservation {
            unconfirmed_exits,
            quarantined_owners,
            active_reapers,
            available_reaper_permits,
        }
    }

    pub async fn probe_reaper_owner(&self, deadline: Duration) -> AppResult<()> {
        containment::reserve_reaper_owner(Arc::clone(&self.registry), deadline)
            .await
            .map(drop)
    }

    fn controlled_policy(
        &self,
        command_timeout: Duration,
        foreground: ForegroundObservation,
        wait_mode: ReaperWaitMode,
    ) -> (GitProcessPolicy, GitReaperTestHandle) {
        let control = ReaperTestControl::new(foreground, wait_mode);
        (
            GitProcessPolicy {
                reap_timeout: None,
                post_spawn_failure: true,
                reaper_control: Some(Arc::clone(&control)),
                containment_registry: Some(Arc::clone(&self.registry)),
                ..GitProcessPolicy::mutation(command_timeout)
            },
            GitReaperTestHandle {
                registry: Arc::clone(&self.registry),
                control,
            },
        )
    }
}

impl GitReaperTestHandle {
    pub fn release(&self) {
        self.release_wait();
    }

    pub fn release_wait(&self) {
        self.control.release_wait();
    }

    pub async fn wait_for_exit(&self, deadline: Duration) -> AppResult<()> {
        self.control.wait_for_completion(deadline).await
    }

    pub async fn wait_for_quarantine(&self, deadline: Duration) -> AppResult<()> {
        self.control.wait_for_completion(deadline).await
    }

    pub fn wait_attempts(&self) -> usize {
        self.control.wait_attempts()
    }

    pub fn mutation_policy(
        &self,
        command_timeout: Duration,
        admission_timeout: Duration,
    ) -> GitProcessPolicy {
        GitProcessTestHarness {
            registry: Arc::clone(&self.registry),
        }
        .mutation_policy(command_timeout, admission_timeout)
    }
}
