use std::sync::Arc;

use crate::{AdmittedCodexBinding, CodexProjectRootAuthority};
use sage_acp_core::{
    adapter::AdapterRuntimeError,
    process::LaunchSpec,
    runtime::{LaunchableRuntime, NativeRuntime, RuntimeFactory},
};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};

use super::CodexRuntime;

pub struct CodexRuntimeFactory {
    binding: Arc<AdmittedCodexBinding>,
    project_root: CodexProjectRootAuthority,
    mcp: sage_acp_core::mcp::McpAdmission,
}

impl CodexRuntimeFactory {
    #[cfg(all(any(test, feature = "test-support"), windows))]
    pub fn from_admitted_binding(
        binding: Arc<AdmittedCodexBinding>,
        project_root: CodexProjectRootAuthority,
    ) -> Self {
        Self::with_mcp(binding, project_root, Default::default())
    }

    pub fn with_mcp(
        binding: Arc<AdmittedCodexBinding>,
        project_root: CodexProjectRootAuthority,
        mcp: sage_acp_core::mcp::McpAdmission,
    ) -> Self {
        Self {
            binding,
            project_root,
            mcp,
        }
    }
}

impl RuntimeFactory for CodexRuntimeFactory {
    fn construct(
        self: Box<Self>,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Result<NativeRuntime, AdapterRuntimeError> {
        CodexRuntime::from_admitted_binding_with_mcp(
            self.binding,
            self.project_root,
            runtime_epoch,
            session_id,
            self.mcp,
        )
        .map(NativeRuntime::new)
    }
}

impl LaunchableRuntime for CodexRuntime {
    fn bind_launch_choices(
        &mut self,
        choices: &[sage_acp_protocol::session_config::ConfigMutation],
    ) {
        self.bind_launch_effort(choices);
    }

    fn launch_spec(&mut self) -> Result<LaunchSpec, AdapterRuntimeError> {
        CodexRuntime::launch_spec(self)
    }
}
