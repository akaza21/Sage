use std::{path::PathBuf, sync::Arc};

use sage_acp_core::{AdapterRuntimeError, McpAdmission, NativeRuntime, RuntimeFactory};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};
use sage_project::ProjectRootAuthority;

use super::{
    super::{AdmittedStandardAcpBinding, binding_environment, profile_directory},
    StandardAcpRuntime,
};

pub trait StandardAcpBindingSource: Send + Sync {
    fn refresh_binding(&self) -> Option<Arc<AdmittedStandardAcpBinding>>;

    fn record_sign_in(&self, _notice: &str) {}

    fn record_sign_in_methods(&self, _methods: Vec<sage_domain::harness::OfferedAuthMethod>) {}

    fn session_ready(&self) {}

    fn usage_cell(&self) -> Option<Arc<sage_acp_protocol::usage::UsageCell>> {
        None
    }
}

pub struct StandardAcpRuntimeFactory {
    source: Arc<dyn StandardAcpBindingSource>,
    binding: Arc<AdmittedStandardAcpBinding>,
    project_root: ProjectRootAuthority,
    additional_roots: Vec<ProjectRootAuthority>,
    mcp: McpAdmission,
    full_access: bool,
    agent_home: Option<PathBuf>,
}

impl StandardAcpRuntimeFactory {
    #[cfg(any(test, feature = "test-support"))]
    pub fn from_admitted_binding(
        source: Arc<dyn StandardAcpBindingSource>,
        binding: Arc<AdmittedStandardAcpBinding>,
        project_root: ProjectRootAuthority,
    ) -> Self {
        Self::with_mcp(source, binding, project_root, McpAdmission::default())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_mcp(
        source: Arc<dyn StandardAcpBindingSource>,
        binding: Arc<AdmittedStandardAcpBinding>,
        project_root: ProjectRootAuthority,
        mcp: McpAdmission,
    ) -> Self {
        Self::with_mcp_and_additional_roots(source, binding, project_root, Vec::new(), mcp)
    }

    pub fn with_mcp_and_additional_roots(
        source: Arc<dyn StandardAcpBindingSource>,
        binding: Arc<AdmittedStandardAcpBinding>,
        project_root: ProjectRootAuthority,
        additional_roots: Vec<ProjectRootAuthority>,
        mcp: McpAdmission,
    ) -> Self {
        let agent_home =
            binding_environment(&binding).and_then(|environment| profile_directory(&environment));
        Self {
            source,
            binding,
            project_root,
            additional_roots,
            mcp,
            full_access: false,
            agent_home,
        }
    }

    pub fn with_full_access(mut self, full_access: bool) -> Self {
        self.full_access = full_access;
        self
    }
}

impl RuntimeFactory for StandardAcpRuntimeFactory {
    fn construct(
        self: Box<Self>,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Result<NativeRuntime, AdapterRuntimeError> {
        let Self {
            source,
            binding,
            project_root,
            additional_roots,
            mcp,
            full_access,
            agent_home,
        } = *self;
        Ok(NativeRuntime::new(
            StandardAcpRuntime::new(
                binding.profile(),
                source,
                binding.binding_digest(),
                runtime_epoch,
                session_id,
                (project_root, additional_roots),
                mcp,
            )
            .with_full_access(full_access)
            .with_agent_home(agent_home),
        ))
    }
}

#[cfg(test)]
impl StandardAcpRuntimeFactory {
    pub(crate) fn with_agent_home(mut self, home: PathBuf) -> Self {
        self.agent_home = Some(home);
        self
    }

    pub(crate) fn construct_with_profile(
        self,
        profile: &'static super::super::StandardAcpProfile,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> NativeRuntime {
        let Self {
            source,
            binding,
            project_root,
            additional_roots,
            mcp,
            full_access,
            agent_home,
        } = self;
        NativeRuntime::new(
            StandardAcpRuntime::new(
                profile,
                source,
                binding.binding_digest(),
                runtime_epoch,
                session_id,
                (project_root, additional_roots),
                mcp,
            )
            .with_full_access(full_access)
            .with_agent_home(agent_home),
        )
    }
}
