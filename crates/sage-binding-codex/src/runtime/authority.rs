use std::sync::Arc;

use sage_core::error::AppResult;

use crate::admission::AdmittedCodexBinding;
use sage_acp_core::{AdapterRuntimeError, OrAdapterError};
use sage_acp_protocol::contract::{SageProjectId, SageRootId};
use sage_project::ProjectRootAuthority;

pub struct CodexProjectRootAuthority(ProjectRootAuthority);

impl CodexProjectRootAuthority {
    pub fn new(authority: ProjectRootAuthority) -> Self {
        Self(authority)
    }

    pub fn authority(&self) -> &ProjectRootAuthority {
        &self.0
    }

    pub fn project_id(&self) -> &SageProjectId {
        self.0.scope().0
    }

    pub fn project_generation(&self) -> sage_acp_protocol::contract::ProjectGeneration {
        self.0.scope().1
    }

    pub fn root_id(&self) -> &SageRootId {
        self.0.scope().2
    }

    pub fn identity_bytes(&self) -> [u8; 24] {
        self.0.identity_bytes()
    }

    pub fn as_path(&self) -> &std::path::Path {
        self.0.as_path()
    }

    pub fn revalidate(&self) -> AppResult<()> {
        self.0.revalidate()
    }

    fn into_inner(self) -> ProjectRootAuthority {
        self.0
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(authority: ProjectRootAuthority) -> Self {
        Self(authority)
    }
}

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
        project_root: CodexProjectRootAuthority,
    ) -> Result<Self, AdapterRuntimeError> {
        binding.revalidate().or_launch_unavailable()?;
        project_root.0.revalidate().or_launch_unavailable()?;
        Ok(Self {
            binding: Some(binding),
            project_root: Some(project_root.into_inner()),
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
