use sage_acp_core::{
    AdapterRuntimeError, ArtifactExpectation, BoundedEnvironment, BoundedOsArgs, LaunchSpec,
    OrAdapterError, contained_launch_spec, digest_from_hex, digest_identity,
};
use sage_project::ProjectRootAuthority;

use super::AdmittedStandardAcpBinding;

pub(crate) fn launch_spec(
    binding: &AdmittedStandardAcpBinding,
    runtime_epoch: u64,
    environment: BoundedEnvironment,
    session_args: &[String],
    project_root: ProjectRootAuthority,
) -> Result<LaunchSpec, AdapterRuntimeError> {
    binding.revalidate().or_launch_unavailable()?;
    let runtime = &binding.candidate().runtime;
    let digest = digest_from_hex(&runtime.sha256).or_launch_unavailable()?;
    let args = BoundedOsArgs::new(binding.launch_args(session_args)).or_launch_unavailable()?;
    let artifact = ArtifactExpectation::new(
        digest_identity(digest),
        runtime.path.clone(),
        digest,
        runtime.byte_len,
    )
    .or_launch_unavailable()?;
    project_root.revalidate().or_launch_unavailable()?;
    Ok(contained_launch_spec(
        digest_identity(binding.binding_digest()),
        runtime_epoch,
        artifact,
        args,
        environment,
        project_root,
    ))
}
