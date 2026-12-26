use std::sync::Arc;

use crate::admission::AdmittedCodexBinding;
use sage_acp_core::{AdapterRuntimeError, OrAdapterError};
use sage_project::ProjectRootAuthority;

pub(super) struct RuntimeLaunchAuthority {
    binding: Option<Arc<AdmittedCodexBinding>>,
    project_root: Option<ProjectRootAuthority>,
}

impl RuntimeLaunchAuthority {
    pub(super) fn metadata_only() -> Self {
        Self {
            binding: None,
            project_root: None,
        }
    }

    pub(super) fn admitted(
        binding: Arc<AdmittedCodexBinding>,
        project_root: ProjectRootAuthority,
    ) -> Result<Self, AdapterRuntimeError> {
        binding.revalidate().or_launch_unavailable()?;
        project_root.revalidate().or_launch_unavailable()?;
        Ok(Self {
            binding: Some(binding),
            project_root: Some(project_root),
        })
    }

    pub(super) fn revalidate(&self) -> Result<(), AdapterRuntimeError> {
        self.binding()?.revalidate().or_launch_unavailable()?;
        self.project_root
            .as_ref()
            .or_launch_unavailable()?
            .revalidate()
            .or_launch_unavailable()
    }

    pub(super) fn binding(&self) -> Result<&AdmittedCodexBinding, AdapterRuntimeError> {
        self.binding.as_deref().or_launch_unavailable()
    }

    pub(super) fn take_project_root(
        &mut self,
    ) -> Result<ProjectRootAuthority, AdapterRuntimeError> {
        self.project_root.take().or_launch_unavailable()
    }
}
