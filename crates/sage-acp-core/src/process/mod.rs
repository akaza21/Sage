// P1 defines the private process contract before P2 connects the runtime.

mod capacity;
pub(crate) mod graceful_exit;
#[cfg(any(debug_assertions, feature = "diagnostics"))]
mod identity;
mod manifest;
pub(crate) mod output_settle;
mod platform;
mod recovery;
mod stderr;
mod supervisor;
#[cfg(any(test, feature = "test-support"))]
mod test_launch;
mod tree;
#[cfg(not(windows))]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(not(windows))]
use unix::{self as native, root as native_tree};
#[cfg(windows)]
use windows::{self as native, root as native_tree};

pub use capacity::{TreeCapacityLease, TreeCapacityPool};
#[cfg(any(debug_assertions, feature = "diagnostics"))]
pub use identity::ProcessIdentityReceipt;
pub use manifest::{ManifestExpectation, ManifestGuard};
pub use platform::PlatformSupervisor;
pub use recovery::{LaunchFailure, LaunchRecovery};
pub use supervisor::{
    ArtifactExpectation, BoundedEnvironment, BoundedOsArgs, EntryPointKind, LaunchSpec,
    ProcessDeadlines, RequiredContainment, TreeExit, TreeLimits, ZeroProcessToken,
};
pub(crate) use supervisor::{environment_variable_bytes, same_variable};
#[cfg(any(test, feature = "test-support"))]
pub use test_launch::{launch_exiting_for_test, launch_fixture_for_test, launch_script_for_test};
pub use tree::{RunningTree, StdinEndpoint, StdoutEndpoint, TreeControl, end_tree_before};

#[cfg(test)]
mod tests;
