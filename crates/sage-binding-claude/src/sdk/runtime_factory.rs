use std::sync::Arc;

use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};

use super::{super::admission::AdmittedClaudeSdkBinding, ClaudeSdkRuntime};
use sage_acp_core::{AdapterRuntimeError, NativeRuntime, OrAdapterError, RuntimeFactory};

pub struct ClaudeSdkRuntimeFactory {
    pub binding: Arc<AdmittedClaudeSdkBinding>,
    pub root: sage_project::ProjectRootAuthority,
    pub mcp: sage_acp_core::McpAdmission,
}

impl RuntimeFactory for ClaudeSdkRuntimeFactory {
    fn construct(
        self: Box<Self>,
        runtime_epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Result<NativeRuntime, AdapterRuntimeError> {
        self.binding.revalidate().or_launch_unavailable()?;
        let known = super::super::known_usage(&self.binding);
        let runtime = ClaudeSdkRuntime::new(
            self.binding,
            Some(self.root),
            self.mcp,
            runtime_epoch,
            session_id,
        );
        if let Some(snapshot) = known {
            runtime.usage.replace(snapshot);
        }
        Ok(NativeRuntime::new(runtime))
    }
}
