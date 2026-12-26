use std::time::{Duration, Instant};

use sage_process::{error::LaunchError, process_group::ProcessGroup};

use super::create;
use crate::process::{
    LaunchFailure, LaunchSpec, PlatformSupervisor, RunningTree, TreeCapacityLease,
    TreeCapacityPool, TreeExit, test_launch::script_spec,
};

fn shell_spec(script: &str) -> LaunchSpec {
    script_spec(7, script)
}

fn launch(spec: &LaunchSpec, lease: TreeCapacityLease) -> Result<RunningTree, LaunchFailure> {
    PlatformSupervisor::launch(spec, lease)
}

#[test]
fn cooperative_supervisor_streams_one_frame_and_releases_its_lease_at_root_exit() {
    let spec = shell_spec("printf '{\"id\":1}\\n'");
    let pool = TreeCapacityPool::live();
    let tree = launch(&spec, pool.try_acquire(spec.limits.descendants).unwrap()).unwrap();
    let (_, mut stdout, control) = tree.into_parts();
    assert_eq!(
        stdout.read_frame().unwrap().unwrap().as_bytes(),
        br#"{"id":1}"#
    );
    assert!(stdout.read_frame().unwrap().is_none());
    assert!(matches!(
        control.wait_zero_before(Instant::now() + Duration::from_secs(1)),
        Ok((TreeExit::Exited { code: Some(0) }, _))
    ));
    assert_eq!(pool.usage(), (0, 0));
}

#[test]
fn cooperative_supervisor_terminates_the_admitted_root_before_releasing_capacity() {
    let _serial = sage_test_support::test_wait::serial_process_guard();
    // Keep the sleeper in the admitted root PID: a shell child can inherit
    // stderr and hold its drain open after the shell itself has been killed.
    let spec = shell_spec("exec sleep 5");
    let pool = TreeCapacityPool::live();
    let tree = launch(&spec, pool.try_acquire(spec.limits.descendants).unwrap()).unwrap();
    let (_, _, control) = tree.into_parts();
    assert_eq!(pool.usage(), (1, spec.limits.descendants));
    assert!(matches!(
        control.terminate_zero(TreeExit::Cancelled),
        Ok((TreeExit::Cancelled, _))
    ));
    assert_eq!(pool.usage(), (0, 0));
}

#[test]
fn an_agent_is_watched_for_as_long_as_it_runs() {
    let _serial = sage_test_support::test_wait::serial_process_guard();
    let mut spec = shell_spec("exec sleep 0.5");
    spec.deadlines.terminate_ms = 100;
    let pool = TreeCapacityPool::live();
    let tree = launch(&spec, pool.try_acquire(spec.limits.descendants).unwrap()).unwrap();
    let (_, _, control) = tree.into_parts();
    assert!(matches!(
        control.observe_root_exit(),
        Ok(TreeExit::Exited { code: Some(0) })
    ));
    assert_eq!(pool.usage(), (0, 0));
}

#[test]
fn a_process_that_keeps_the_agents_output_open_does_not_keep_the_agent_from_closing() {
    let _serial = sage_test_support::test_wait::serial_process_guard();
    let spec = shell_spec("sleep 5 & echo '{}'; exec sleep 5");
    let pool = TreeCapacityPool::live();
    let tree = launch(&spec, pool.try_acquire(spec.limits.descendants).unwrap()).unwrap();
    let (_, mut stdout, control) = tree.into_parts();
    stdout.read_frame().unwrap();
    control.0.root.child.lock().unwrap().kill().unwrap();
    assert!(
        control
            .wait_zero_before(Instant::now() + Duration::from_secs(2))
            .is_ok()
    );
    assert_eq!(pool.usage(), (0, 0));
}

#[test]
fn a_started_program_is_ended_before_its_failed_launch_counts_as_zero() {
    let _serial = sage_test_support::test_wait::serial_process_guard();
    let spec = shell_spec("exec sleep 60");
    let pool = TreeCapacityPool::live();
    let mut lease = pool.try_acquire(spec.limits.descendants).unwrap();
    let created = create(&spec, &lease).unwrap();
    let leader = created.root.child.lock().unwrap().id();
    lease.activate();
    let failure = LaunchFailure::after_spawn(LaunchError::Io, lease, &spec, created.root, None);
    assert_eq!(failure.error(), LaunchError::Io);
    assert_eq!(failure.into_zero_process().unwrap().runtime_epoch(), 7);
    let group = ProcessGroup::led_by(leader).unwrap();
    assert!(group.is_empty());
    assert_eq!(pool.usage(), (0, 0));
}

#[test]
fn cooperative_supervisor_rejects_artifact_drift_before_spawn_and_releases_capacity() {
    let mut spec = shell_spec("exit 0");
    spec.artifact.sha256[0] ^= 0xff;
    let pool = TreeCapacityPool::live();
    let failure = match launch(&spec, pool.try_acquire(spec.limits.descendants).unwrap()) {
        Ok(_) => panic!("artifact drift must fail before spawn"),
        Err(failure) => failure,
    };

    assert_eq!(failure.error(), LaunchError::IdentityMismatch);
    assert!(failure.into_zero_process().is_ok());
    assert_eq!(pool.usage(), (0, 0));
}
