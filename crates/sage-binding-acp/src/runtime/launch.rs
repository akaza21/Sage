use sage_acp_core::{AdapterRuntimeError, BoundedEnvironment, LaunchSpec, LaunchableRuntime};

use super::{
    super::{AcpLaunchAuthority, environment::launch_environment},
    StandardAcpRuntime,
};

impl LaunchableRuntime for StandardAcpRuntime {
    fn launch_spec(&mut self) -> Result<LaunchSpec, AdapterRuntimeError> {
        let project_root = self
            .project_root
            .take()
            .ok_or(AdapterRuntimeError::LaunchUnavailable)?;
        let binding = self
            .source
            .refresh_binding()
            .ok_or(AdapterRuntimeError::LaunchUnavailable)?;
        if binding.binding_digest() != self.binding_digest
            || !std::ptr::eq(binding.profile(), self.profile)
        {
            return Err(AdapterRuntimeError::LaunchUnavailable);
        }
        let entries = launch_environment(self.profile);
        let mut profile_args = Vec::new();
        if self.full_access
            && let Some(flag) = self.profile.full_access_arg
        {
            profile_args.push(flag.to_owned());
        }
        if self.handshake.has_http_or_sse_mcp()
            && let Some(flag) = self.profile.http_mcp_arg
        {
            profile_args.push(flag.to_owned());
        }
        if let Some(flag) = self.profile.add_dir_arg {
            for extra in self
                .additional_project_roots
                .iter()
                .take(sage_acp_core::MAX_ADDITIONAL_DIRS)
            {
                extra
                    .revalidate()
                    .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
                let simplified = sage_core::win32_path::simplified(extra.as_path());
                let path_str = simplified
                    .to_str()
                    .filter(|value| !value.is_empty())
                    .ok_or(AdapterRuntimeError::LaunchUnavailable)?;
                profile_args.push(flag.to_owned());
                profile_args.push(path_str.to_owned());
            }
        }
        AcpLaunchAuthority::from_admitted_binding_with_args(
            &binding,
            self.runtime_epoch.get(),
            BoundedEnvironment::new(entries).map_err(|_| AdapterRuntimeError::LaunchUnavailable)?,
            profile_args,
        )?
        .into_launch_spec(project_root)
    }
}
