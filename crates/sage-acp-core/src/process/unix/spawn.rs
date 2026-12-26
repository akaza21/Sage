use std::{fs::File, os::fd::OwnedFd, process::Command};

use sage_process::{error::LaunchError, process_group};

use super::root::NativeTree;
use crate::payload::sha256_of;
use crate::process::{
    TreeCapacityLease,
    recovery::Created,
    supervisor::{LaunchSpec, RequiredContainment},
};

pub(in crate::process) fn create(
    spec: &LaunchSpec,
    lease: &TreeCapacityLease,
) -> Result<Created, LaunchError> {
    if spec.required_guarantee != RequiredContainment::TrustedCooperativeTree
        || !lease.matches(spec.limits.descendants)
    {
        return Err(LaunchError::ContainmentFailure);
    }
    verify_artifact(spec)
        .filter(|()| spec.project_root.revalidate().is_ok())
        .ok_or(LaunchError::IdentityMismatch)?;
    let pipe = || std::io::pipe().map_err(|_| LaunchError::Io);
    let (stdin, stdout, stderr) = (pipe()?, pipe()?, pipe()?);
    let mut command = Command::new(&spec.artifact.canonical_absolute_path);
    command
        .args(spec.fixed_args.as_slice())
        .current_dir(spec.project_root.as_path())
        .env_clear()
        .envs(spec.environment.as_slice().iter().cloned())
        .stdin(stdin.0)
        .stdout(stdout.1)
        .stderr(stderr.1);
    process_group::isolate(&mut command);
    let child = command.spawn().map_err(|_| LaunchError::Io)?;
    Ok(Created {
        root: NativeTree::new(child, spec),
        stdio: [stdin.1.into(), stdout.0.into(), stderr.0.into()].map(|end: OwnedFd| end.into()),
        _manifest: None,
    })
}

fn verify_artifact(spec: &LaunchSpec) -> Option<()> {
    let expected = &spec.artifact;
    let path = std::fs::canonicalize(&expected.canonical_absolute_path).ok()?;
    let file = File::open(&path).ok()?;
    (path == expected.canonical_absolute_path
        && sha256_of(file, expected.byte_len)? == expected.sha256)
        .then_some(())
}
