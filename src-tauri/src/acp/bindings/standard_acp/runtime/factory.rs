use std::sync::Arc;

use crate::{
    acp::{
        bindings::{
            adapter::AdapterRuntimeError,
            runtime::{NativeRuntime, RuntimeFactory},
        },
        mcp::McpAdmission,
    },
    project_registry::ProjectRootAuthority,
};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};

use super::{super::AdmittedStandardAcpBinding, StandardAcpRuntime};

pub(crate) trait StandardAcpBindingSource: Send + Sync {
    fn refresh_binding(&self) -> Option<Arc<AdmittedStandardAcpBinding>>;

    /// Keeps the sign-in notice the agent's methods produced, so the harness
    /// list can show it. Curated sources already carry their own guidance.
    fn record_sign_in(&self, _notice: &str) {}

    /// Keeps the bounded auth methods advertised on a sign-in refusal so the
    /// WebView can present a generic auth method picker.
    fn record_sign_in_methods(&self, _methods: Vec<sage_domain::harness::OfferedAuthMethod>) {}

    fn session_ready(&self) {}

    fn usage_cell(&self) -> Option<Arc<sage_acp_protocol::usage::UsageCell>> {
        None
    }
}

pub(crate) struct StandardAcpRuntimeFactory {
    source: Arc<dyn StandardAcpBindingSource>,
    binding: Arc<AdmittedStandardAcpBinding>,
    project_root: ProjectRootAuthority,
    additional_roots: Vec<ProjectRootAuthority>,
    mcp: McpAdmission,
}

impl StandardAcpRuntimeFactory {
    #[cfg(test)]
    pub(crate) fn from_admitted_binding(
        source: Arc<dyn StandardAcpBindingSource>,
        binding: Arc<AdmittedStandardAcpBinding>,
        project_root: ProjectRootAuthority,
    ) -> Self {
        Self::with_mcp(source, binding, project_root, McpAdmission::default())
    }

    #[cfg(test)]
    pub(crate) fn with_mcp(
        source: Arc<dyn StandardAcpBindingSource>,
        binding: Arc<AdmittedStandardAcpBinding>,
        project_root: ProjectRootAuthority,
        mcp: McpAdmission,
    ) -> Self {
        Self::with_mcp_and_additional_roots(source, binding, project_root, Vec::new(), mcp)
    }

    pub(crate) fn with_mcp_and_additional_roots(
        source: Arc<dyn StandardAcpBindingSource>,
        binding: Arc<AdmittedStandardAcpBinding>,
        project_root: ProjectRootAuthority,
        additional_roots: Vec<ProjectRootAuthority>,
        mcp: McpAdmission,
    ) -> Self {
        Self {
            source,
            binding,
            project_root,
            additional_roots,
            mcp,
        }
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
        } = *self;
        Ok(NativeRuntime::new(StandardAcpRuntime::new(
            binding.profile(),
            source,
            binding.binding_digest(),
            runtime_epoch,
            session_id,
            (project_root, additional_roots),
            mcp,
        )))
    }
}
