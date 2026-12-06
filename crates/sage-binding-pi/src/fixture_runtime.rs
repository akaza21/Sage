use std::sync::Arc;

use sage_acp_core::{
    adapter::AdapterRuntimeError,
    process::LaunchSpec,
    runtime::{NativeRuntime, RuntimeFactory},
};
use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};

use super::{PiLaunch, PiRuntime, fixture_admission::PiFixtureBinding};

pub struct PiFixtureRuntimeFactory {
    pub binding: Arc<PiFixtureBinding>,
    pub root: sage_project::ProjectRootAuthority,
    pub mcp: sage_acp_core::mcp::McpAdmission,
}

impl RuntimeFactory for PiFixtureRuntimeFactory {
    fn construct(
        self: Box<Self>,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Result<NativeRuntime, AdapterRuntimeError> {
        if !self.mcp.is_empty() {
            return Err(AdapterRuntimeError::LaunchUnavailable);
        }
        let mut adapter =
            PiRuntime::from_fixture_binding(&self.binding, runtime_epoch, session_id)?;
        if self.binding.bridge_installed() {
            adapter.enable_bridge_for_root(&self.root)?;
        }
        Ok(NativeRuntime::new(adapter.with_launch(FixturePi {
            binding: self.binding,
            root: Some(self.root),
            mcp: self.mcp,
        })))
    }
}

struct FixturePi {
    binding: Arc<PiFixtureBinding>,
    root: Option<sage_project::ProjectRootAuthority>,
    mcp: sage_acp_core::mcp::McpAdmission,
}

impl PiLaunch for FixturePi {
    fn launch_spec(&mut self, epoch: RuntimeEpoch) -> Result<LaunchSpec, AdapterRuntimeError> {
        let root = self
            .root
            .take()
            .ok_or(AdapterRuntimeError::LaunchUnavailable)?;
        self.binding.launch(epoch.get(), root, &self.mcp)
    }
}
