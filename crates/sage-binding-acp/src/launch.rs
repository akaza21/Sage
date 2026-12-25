use std::{ffi::OsString, path::PathBuf};

use sage_acp_core::{
    AdapterRuntimeError, ArtifactExpectation, BoundedEnvironment, BoundedOsArgs, LaunchSpec,
    OrAdapterError, contained_launch_spec, digest_identity,
};
use sage_project::ProjectRootAuthority;

use super::{AdmittedStandardAcpBinding, StandardAcpProfile};

pub(crate) struct AcpLaunchAuthority {
    profile: &'static StandardAcpProfile,
    binding_digest: [u8; 32],
    runtime_epoch: u64,
    runtime_path: PathBuf,
    runtime_sha256: [u8; 32],
    runtime_byte_len: u64,
    environment: BoundedEnvironment,
    extra_args: Vec<String>,
}

impl AcpLaunchAuthority {
    #[cfg(test)]
    pub(crate) fn from_admitted_binding(
        binding: &AdmittedStandardAcpBinding,
        runtime_epoch: u64,
        environment: BoundedEnvironment,
    ) -> Result<Self, AdapterRuntimeError> {
        Self::from_admitted_binding_with_args(binding, runtime_epoch, environment, Vec::new())
    }

    pub(crate) fn from_admitted_binding_with_args(
        binding: &AdmittedStandardAcpBinding,
        runtime_epoch: u64,
        environment: BoundedEnvironment,
        profile_args: Vec<String>,
    ) -> Result<Self, AdapterRuntimeError> {
        binding.revalidate().or_launch_unavailable()?;
        let candidate = binding.candidate();
        let mut extra_args = profile_args;
        extra_args.extend(binding.extension().args.iter().cloned());
        Ok(Self {
            profile: binding.profile(),
            binding_digest: binding.binding_digest(),
            runtime_epoch,
            runtime_path: candidate.runtime.path.clone(),
            runtime_sha256: sage_acp_core::digest_from_hex(&candidate.runtime.sha256)
                .or_launch_unavailable()?,
            runtime_byte_len: candidate.runtime.byte_len,
            environment,
            extra_args,
        })
    }

    pub(crate) fn into_launch_spec(
        self,
        project_root: ProjectRootAuthority,
    ) -> Result<LaunchSpec, AdapterRuntimeError> {
        let fixed_args = BoundedOsArgs::new(self.fixed_args()).or_launch_unavailable()?;
        let artifact = ArtifactExpectation::new(
            digest_identity(self.runtime_sha256),
            self.runtime_path,
            self.runtime_sha256,
            self.runtime_byte_len,
        )
        .or_launch_unavailable()?;
        project_root.revalidate().or_launch_unavailable()?;
        Ok(contained_launch_spec(
            digest_identity(self.binding_digest),
            self.runtime_epoch,
            artifact,
            fixed_args,
            self.environment,
            project_root,
        ))
    }

    fn fixed_args(&self) -> Vec<OsString> {
        let mut fixed_args = Vec::with_capacity(
            self.profile
                .fixed_args
                .len()
                .saturating_add(self.extra_args.len()),
        );
        fixed_args.extend(self.profile.fixed_args.iter().map(OsString::from));
        fixed_args.extend(self.extra_args.iter().map(OsString::from));
        fixed_args
    }
}
