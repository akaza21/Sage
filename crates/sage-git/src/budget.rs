use std::time::Duration;

use sage_domain::file_operations::GitFileMutationAction;

const READ_SECS: u64 = 10;
const MUTATION_SECS: u64 = 20;
const REMOTE_SECS: u64 = 120;
const CLONE_SECS: u64 = 24 * 60 * 60;
const ADMISSION_SECS: u64 = REMOTE_SECS;
const REAP_SECS: u64 = 5;

pub const READ: Duration = deadline(READ_SECS);
pub(crate) const MUTATION: Duration = deadline(MUTATION_SECS);
/// Commands that write files in the folder. Stopping one leaves it half changed.
pub(crate) const UNTIL_DONE: Duration = if cfg!(any(test, feature = "test-support")) {
    MUTATION
} else {
    Duration::MAX
};
/// A clone ends when it is done or the person cancels it.
pub(crate) const CLONE: Duration = deadline(CLONE_SECS);
pub(crate) const REMOTE: Duration = deadline(REMOTE_SECS);
pub(crate) const ADMISSION: Duration = deadline(ADMISSION_SECS);
pub const REAP: Duration = deadline(REAP_SECS);

pub(crate) fn mutation(action: GitFileMutationAction) -> Duration {
    match action {
        GitFileMutationAction::Stage | GitFileMutationAction::Unstage => MUTATION,
        _ => UNTIL_DONE,
    }
}

#[cfg(not(any(test, feature = "test-support")))]
const fn deadline(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

#[cfg(any(test, feature = "test-support"))]
const fn deadline(_seconds: u64) -> Duration {
    sage_test_support::test_wait::BUDGET
}
