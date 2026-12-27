use std::{ffi::OsString, path::PathBuf};

use sage_acp_protocol::contract::{ProjectGeneration, SageProjectId, SageRootId};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{
    ArtifactExpectation, BoundedEnvironment, BoundedOsArgs, LaunchSpec, PlatformSupervisor,
    RequiredContainment, RunningTree, TreeCapacityPool,
};

/// A root that exits by itself with `code`, without Sage asking it to.
pub fn launch_exiting_for_test(runtime_epoch: u64, code: u8) -> RunningTree {
    launch_script_for_test(runtime_epoch, &format!("exit {code}"))
}

/// A root that runs `script` in the system's own shell.
pub fn launch_script_for_test(runtime_epoch: u64, script: &str) -> RunningTree {
    launch(&script_spec(runtime_epoch, script)).unwrap()
}

#[cfg(not(windows))]
pub fn launch_fixture_for_test(runtime_epoch: u64) -> RunningTree {
    launch_script_for_test(runtime_epoch, "exec sleep 30")
}

#[cfg(windows)]
pub fn launch_fixture_for_test(runtime_epoch: u64) -> RunningTree {
    const SETTLE: std::time::Duration = std::time::Duration::from_millis(250);

    let signal = format!("SageAcpProcessFixture{}", Uuid::new_v4().as_simple());
    let candidates = [
        ("waitfor.exe", vec!["/t", "30", &signal]),
        ("ping.exe", vec!["-n", "31", "-w", "1000", "127.0.0.1"]),
    ];
    candidates
        .into_iter()
        .find_map(|(program, args)| {
            let tree = launch(&system_spec(runtime_epoch, program, &args)).ok()?;
            std::thread::sleep(SETTLE);
            let runs = tree.control.native_exit_code_if_exited() == Ok(None);
            runs.then_some(tree)
        })
        .expect("a Windows system program stays alive for the live process fixture")
}

#[cfg(not(windows))]
pub(super) fn script_spec(runtime_epoch: u64, script: &str) -> LaunchSpec {
    let args = ["-c", script].map(OsString::from).to_vec();
    spec(runtime_epoch, "/bin/sh".into(), args, Vec::new())
}

#[cfg(windows)]
fn script_spec(runtime_epoch: u64, script: &str) -> LaunchSpec {
    system_spec(runtime_epoch, "cmd.exe", &["/c", script])
}

#[cfg(windows)]
fn system_spec(runtime_epoch: u64, program: &str, args: &[&str]) -> LaunchSpec {
    let system_root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let executable = PathBuf::from(&system_root).join("System32").join(program);
    let args = args.iter().map(OsString::from).collect();
    let environment = vec![("SystemRoot".into(), system_root)];
    spec(runtime_epoch, executable, args, environment)
}

fn launch(spec: &LaunchSpec) -> Result<RunningTree, super::LaunchFailure> {
    let pool = TreeCapacityPool::live();
    PlatformSupervisor::launch(spec, pool.try_acquire(spec.limits.descendants).unwrap())
}

pub(super) fn spec(
    runtime_epoch: u64,
    executable: PathBuf,
    args: Vec<OsString>,
    environment: Vec<(OsString, OsString)>,
) -> LaunchSpec {
    let executable = executable.canonicalize().unwrap();
    let contents = std::fs::read(&executable).unwrap();
    let project_root = sage_project::ProjectRootAuthority::for_test(
        SageProjectId::parse("project-process-fixture").unwrap(),
        ProjectGeneration::ZERO,
        SageRootId::parse("root-process-fixture").unwrap(),
        &std::env::current_dir().unwrap(),
    )
    .unwrap();
    LaunchSpec::new(
        Uuid::nil(),
        runtime_epoch,
        ArtifactExpectation::new(
            Uuid::nil(),
            executable,
            Sha256::digest(&contents).into(),
            contents.len() as u64,
        )
        .unwrap(),
        BoundedOsArgs::new(args).unwrap(),
        BoundedEnvironment::new(environment).unwrap(),
        project_root,
        if cfg!(windows) {
            RequiredContainment::EnforcedTree
        } else {
            RequiredContainment::TrustedCooperativeTree
        },
    )
}
