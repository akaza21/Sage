use std::time::Duration;

#[cfg(any(test, feature = "test-support"))]
use std::sync::Arc;

#[cfg(any(test, feature = "test-support"))]
use super::{containment, test_support};
use crate::budget;

#[cfg(any(test, feature = "test-support"))]
pub(super) type GitProcessHook = Arc<dyn Fn() + Send + Sync>;
#[cfg(any(test, feature = "test-support"))]
pub(super) type GitSpawnHook = Arc<dyn Fn(u32) + Send + Sync>;

#[derive(Clone)]
pub struct GitProcessPolicy {
    pub(super) stdin: Option<Vec<u8>>,
    pub(super) command_timeout: Duration,
    pub(super) admission_timeout: Duration,
    pub(super) reap_timeout: Option<Duration>,
    pub(super) mutation: bool,
    pub(super) visible_effect: bool,
    pub(super) high_priority: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) post_reap_failure: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) post_spawn_failure: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) stdout_reader_failure: bool,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) reaper_control: Option<Arc<test_support::ReaperTestControl>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) containment_registry: Option<Arc<containment::ContainmentRegistry>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) before_spawn_hook: Option<GitProcessHook>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) after_process_hook: Option<GitProcessHook>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) spawned_hook: Option<GitSpawnHook>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) deadline_wait_gate: Option<Arc<test_support::DeadlineWaitGate>>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) trace2_event: Option<std::path::PathBuf>,
}

impl GitProcessPolicy {
    pub(crate) fn with_stdin(mut self, input: Vec<u8>) -> Self {
        self.stdin = Some(input);
        self
    }

    pub fn mutation(command_timeout: Duration) -> Self {
        Self {
            stdin: None,
            command_timeout,
            admission_timeout: budget::ADMISSION,
            reap_timeout: Some(budget::REAP),
            mutation: true,
            visible_effect: true,
            high_priority: true,
            #[cfg(any(test, feature = "test-support"))]
            post_reap_failure: false,
            #[cfg(any(test, feature = "test-support"))]
            post_spawn_failure: false,
            #[cfg(any(test, feature = "test-support"))]
            stdout_reader_failure: false,
            #[cfg(any(test, feature = "test-support"))]
            reaper_control: None,
            #[cfg(any(test, feature = "test-support"))]
            containment_registry: Some(containment::ContainmentRegistry::isolated()),
            #[cfg(any(test, feature = "test-support"))]
            before_spawn_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            after_process_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            spawned_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            deadline_wait_gate: None,
            #[cfg(any(test, feature = "test-support"))]
            trace2_event: None,
        }
    }

    pub(crate) fn read(command_timeout: Duration) -> Self {
        Self {
            stdin: None,
            command_timeout,
            admission_timeout: budget::ADMISSION,
            reap_timeout: Some(budget::REAP),
            mutation: false,
            visible_effect: false,
            high_priority: false,
            #[cfg(any(test, feature = "test-support"))]
            post_reap_failure: false,
            #[cfg(any(test, feature = "test-support"))]
            post_spawn_failure: false,
            #[cfg(any(test, feature = "test-support"))]
            stdout_reader_failure: false,
            #[cfg(any(test, feature = "test-support"))]
            reaper_control: None,
            #[cfg(any(test, feature = "test-support"))]
            containment_registry: Some(containment::ContainmentRegistry::isolated()),
            #[cfg(any(test, feature = "test-support"))]
            before_spawn_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            after_process_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            spawned_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            deadline_wait_gate: None,
            #[cfg(any(test, feature = "test-support"))]
            trace2_event: None,
        }
    }

    pub(crate) fn user_read(command_timeout: Duration) -> Self {
        let mut policy = Self::read(command_timeout);
        policy.high_priority = true;
        policy
    }

    pub(crate) fn pre_ref_mutation(&self, command_timeout: Duration) -> Self {
        Self {
            stdin: None,
            command_timeout,
            admission_timeout: self.admission_timeout,
            reap_timeout: Some(budget::REAP),
            mutation: true,
            visible_effect: false,
            high_priority: true,
            #[cfg(any(test, feature = "test-support"))]
            post_reap_failure: false,
            #[cfg(any(test, feature = "test-support"))]
            post_spawn_failure: false,
            #[cfg(any(test, feature = "test-support"))]
            stdout_reader_failure: false,
            #[cfg(any(test, feature = "test-support"))]
            reaper_control: None,
            #[cfg(any(test, feature = "test-support"))]
            containment_registry: self.containment_registry.clone(),
            #[cfg(any(test, feature = "test-support"))]
            before_spawn_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            after_process_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            spawned_hook: None,
            #[cfg(any(test, feature = "test-support"))]
            deadline_wait_gate: None,
            #[cfg(any(test, feature = "test-support"))]
            trace2_event: None,
        }
    }

    pub(crate) fn has_visible_effect(&self) -> bool {
        self.visible_effect
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn after_process_hook(&self) -> Option<GitProcessHook> {
        self.after_process_hook.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_test_policies_do_not_share_git_containment_capacity() {
        let first = GitProcessPolicy::mutation(Duration::from_secs(1));
        let second = GitProcessPolicy::read(Duration::from_secs(1));

        assert!(!Arc::ptr_eq(
            first
                .containment_registry
                .as_ref()
                .expect("test mutation policy has isolated containment"),
            second
                .containment_registry
                .as_ref()
                .expect("test read policy has isolated containment"),
        ));
    }
}
