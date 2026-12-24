use std::ffi::OsString;

use super::CodexRuntime;
use sage_acp_core::{
    AdapterRuntimeError, ArtifactExpectation, BoundedEnvironment, BoundedOsArgs, LaunchSpec,
    contained_launch_spec, digest_identity,
};

impl CodexRuntime {
    pub fn launch_spec(&mut self) -> Result<LaunchSpec, AdapterRuntimeError> {
        self.launch_authority.revalidate()?;
        let binding = self.launch_authority.binding()?;
        let entrypoint = binding.entrypoint();
        let mut environment: Vec<_> = binding
            .launch_environment()
            .iter()
            .map(|(key, value)| (OsString::from(key), OsString::from(value)))
            .collect();
        environment.extend(
            self.mcp
                .codex_environment()
                .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?
                .into_iter()
                .map(|(key, value)| (OsString::from(key), OsString::from(value))),
        );
        let binding_id = digest_identity(binding.binding_digest());
        let runtime_epoch = self.inner.runtime_epoch().get();
        #[cfg(windows)]
        let artifact = if is_batch_launcher(&entrypoint.path) {
            ArtifactExpectation::windows_batch_launcher(
                digest_identity(entrypoint.sha256),
                entrypoint.path.clone(),
                entrypoint.sha256,
                entrypoint.byte_len,
                |directory, manifest| {
                    sage_acp_core::npm_package_bin_from_manifest(
                        directory,
                        "@openai/codex",
                        "codex",
                        manifest,
                    )
                },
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
        let artifact = artifact.with_manifest(binding.package_manifest().cloned());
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

#[cfg(windows)]
fn is_batch_launcher(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("cmd" | "bat")
    )
}
