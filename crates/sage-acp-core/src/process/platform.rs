use super::{
    TreeCapacityLease, native,
    recovery::{LaunchFailure, run_created},
    supervisor::LaunchSpec,
    tree::RunningTree,
};

pub struct PlatformSupervisor;

impl PlatformSupervisor {
    pub fn launch(
        spec: &LaunchSpec,
        lease: TreeCapacityLease,
    ) -> Result<RunningTree, LaunchFailure> {
        match native::create(spec, &lease) {
            Ok(created) => run_created(spec, lease, created),
            Err(error) => Err(LaunchFailure::before_spawn(error, lease, spec)),
        }
    }
}
