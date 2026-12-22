use std::sync::Arc;

use sage_acp_core::{AdapterRuntimeError, LaunchSpec, NativeRuntime, RuntimeFactory};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};

use super::{PiLaunch, PiRuntime, native_admission::AdmittedPiBinding};

pub struct PiNativeRuntimeFactory {
    pub binding: Arc<AdmittedPiBinding>,
    pub root: sage_project::ProjectRootAuthority,
    pub mcp: sage_acp_core::McpAdmission,
}

impl RuntimeFactory for PiNativeRuntimeFactory {
    fn construct(
        self: Box<Self>,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Result<NativeRuntime, AdapterRuntimeError> {
        self.binding
            .revalidate()
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        let mut adapter = PiRuntime::from_native_binding(
            self.binding.binding_digest(),
            runtime_epoch,
            session_id,
        );
        super::bridge::install::installed(self.binding.harness_version())
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        adapter.enable_bridge_for_root(&self.root)?;
        let artifact_tools = if let Some(capability) = self.mcp.artifact_capability() {
            adapter.set_artifact_capability(Arc::clone(capability));
            true
        } else {
            false
        };
        let agents_tools = if let Some(capability) = self.mcp.agents_capability() {
            adapter.set_agents_capability(Arc::clone(capability));
            true
        } else {
            false
        };
        Ok(NativeRuntime::new(adapter.with_launch(InstalledPi {
            binding: self.binding,
            root: Some(self.root),
            artifact_tools,
            agents_tools,
            launch_model: None,
            launch_thinking: None,
        })))
    }
}

struct InstalledPi {
    binding: Arc<AdmittedPiBinding>,
    root: Option<sage_project::ProjectRootAuthority>,
    artifact_tools: bool,
    agents_tools: bool,
    launch_model: Option<String>,
    launch_thinking: Option<String>,
}

impl PiLaunch for InstalledPi {
    fn harness_version(&self) -> Option<&str> {
        Some(self.binding.harness_version())
    }
    fn bind_launch_model(&mut self, model: Option<&str>) {
        self.launch_model = model.map(str::to_owned);
    }
    fn bind_launch_thinking(&mut self, thinking: Option<&str>) {
        self.launch_thinking = thinking.map(str::to_owned);
    }
    fn revalidate_title(&self) -> Result<(), AdapterRuntimeError> {
        self.binding
            .revalidate()
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)
    }
    fn launch_spec(&mut self, epoch: RuntimeEpoch) -> Result<LaunchSpec, AdapterRuntimeError> {
        let root = self
            .root
            .take()
            .ok_or(AdapterRuntimeError::LaunchUnavailable)?;
        self.binding.launch_spec_for_model(
            epoch.get(),
            root,
            self.artifact_tools,
            self.agents_tools,
            self.launch_model.as_deref(),
            self.launch_thinking.as_deref(),
        )
    }
}
