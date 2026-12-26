mod artifact;
mod batch;
#[cfg(test)]
mod descendant_settlement_tests;
mod encoding;
#[cfg(any(debug_assertions, feature = "diagnostics"))]
mod identity;
mod native;
pub(super) mod root;
mod suspended;
#[cfg(test)]
mod suspended_tests;

use sage_process::{error::LaunchError, job::JobBoundary};

pub(super) use artifact::open_pinned_regular_file;

use super::{
    TreeCapacityLease,
    manifest::ManifestExpectation,
    recovery::Created,
    supervisor::{EntryPointKind, LaunchSpec, RequiredContainment},
};
use artifact::VerifiedArtifact;
use batch::node_launch_plan;
use encoding::{command_line, environment_block, wide_z};

const MAX_WINDOWS_WIDE: usize = 32_767;

pub(super) fn create(spec: &LaunchSpec, lease: &TreeCapacityLease) -> Result<Created, LaunchError> {
    if spec.required_guarantee != RequiredContainment::EnforcedTree
        || spec.limits.active_processes != spec.limits.descendants.saturating_add(1)
        || !lease.matches(spec.limits.descendants)
    {
        return Err(LaunchError::ContainmentFailure);
    }
    let artifact = VerifiedArtifact::open(spec)?;
    let manifest = spec
        .artifact
        .manifest
        .as_ref()
        .map(ManifestExpectation::open_guard)
        .transpose()?;
    #[cfg(any(test, feature = "test-support"))]
    if let Some(hook) = &spec.test_after_artifact_verified {
        hook();
    }
    spec.project_root
        .revalidate()
        .map_err(|_| LaunchError::IdentityMismatch)?;
    let job = JobBoundary::create(spec.limits.active_processes)?;
    let (program, args) = match spec.artifact.entrypoint_kind {
        EntryPointKind::NativeExecutable => (
            artifact.canonical_path.clone(),
            spec.fixed_args.as_slice().to_vec(),
        ),
        EntryPointKind::WindowsBatchLauncher => node_launch_plan(&artifact, spec)?,
    };
    // The child sees ordinary paths: Node reports its own executable path
    // from what it was started with, and runtimes and harnesses resolve,
    // fork or name folders after these paths. Sage keeps the verbatim
    // canonical paths only for its own identity checks.
    let (image, args) = sage_core::win32_path::ordinary_invocation(&program, &args);
    let mut command_line = command_line(&image, &args)?;
    let environment = environment_block(spec.environment.as_slice())?;
    let application = wide_z(image.as_os_str())?;
    // Harnesses derive state from their working directory (Pi names its
    // session folder after it), so they must see the root's ordinary spelling
    // rather than the verbatim canonical one.
    let cwd = wide_z(sage_core::win32_path::simplified(spec.project_root.as_path()).as_os_str())?;
    // Batch launchers remain writable because npm may update them concurrently.
    // Ensure the exact discovered launcher has not drifted after parsing it and
    // before node receives the derived Codex script path.
    artifact.revalidate(spec, "pre-spawn .cmd")?;
    let created = suspended::create(&application, &mut command_line, &cwd, Some(&environment))?;
    Ok(Created {
        root: root::NativeTree::suspended(created.root, job, artifact, image, spec),
        stdio: created.stdio,
        _manifest: manifest,
    })
}
