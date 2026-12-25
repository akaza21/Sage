use std::ffi::OsString;

use super::CodexRuntime;
#[cfg(windows)]
use crate::admission::is_batch_launcher;
use sage_acp_core::{
    AdapterRuntimeError, ArtifactExpectation, BoundedEnvironment, BoundedOsArgs, LaunchSpec,
    contained_launch_spec, digest_identity, set_variable,
};

impl CodexRuntime {
    pub fn launch_spec(&mut self) -> Result<LaunchSpec, AdapterRuntimeError> {
        self.launch_authority.revalidate()?;
        let binding = self.launch_authority.binding()?;
        let entrypoint = binding.entrypoint();
        let mut environment = binding.launch_environment();
        for (key, value) in self
            .mcp
            .codex_environment()
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?
        {
            set_variable(&mut environment, &key, value);
        }
        let binding_id = digest_identity(binding.binding_digest());
        let runtime_epoch = self.inner.runtime_epoch().get();
        #[cfg(windows)]
        let artifact = if let Some(npm) = binding
            .npm_launch()
            .filter(|_| is_batch_launcher(&entrypoint.path))
        {
            ArtifactExpectation::windows_batch_launcher(
                digest_identity(entrypoint.sha256),
                entrypoint.path.clone(),
                entrypoint.sha256,
                entrypoint.byte_len,
                npm.script.clone(),
            )
        } else {
            ArtifactExpectation::new(
                digest_identity(entrypoint.sha256),
                entrypoint.path.clone(),
                entrypoint.sha256,
                entrypoint.byte_len,
            )
        };
        #[cfg(not(windows))]
        let artifact = ArtifactExpectation::new(
            digest_identity(entrypoint.sha256),
            entrypoint.path.clone(),
            entrypoint.sha256,
            entrypoint.byte_len,
        );
        let artifact = artifact.map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        #[cfg(windows)]
        let artifact = artifact.with_manifest(binding.npm_launch().map(|npm| npm.manifest.clone()));
        let fixed_args = BoundedOsArgs::new(vec![OsString::from("app-server")])
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        let environment = BoundedEnvironment::new(environment)
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        let project_root = self.launch_authority.take_project_root()?;
        Ok(contained_launch_spec(
            binding_id,
            runtime_epoch,
            artifact,
            fixed_args,
            environment,
            project_root,
        ))
    }
}
