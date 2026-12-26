//! Why launching or containing a child process failed.

use std::sync::PoisonError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchError {
    ArgumentLimit,
    CapacityUnavailable,
    ContainmentFailure,
    Deadline,
    EnvironmentLimit,
    IdentityMismatch,
    InvalidAbsolutePath,
    InvalidArgument,
    InvalidEnvironment,
    Io,
    PlatformUnavailable,
    StdioLimit,
}

impl<T> From<PoisonError<T>> for LaunchError {
    fn from(_: PoisonError<T>) -> Self {
        Self::ContainmentFailure
    }
}
