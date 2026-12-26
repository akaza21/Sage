use std::sync::Arc;

use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};

use super::{
    super::{admission::AdmittedClaudeSdkBinding, runtime_translate::SdkTranslator},
    ClaudeSdkRuntime, Steering,
};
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

impl ClaudeSdkRuntime {
    pub(super) fn new(
        binding: Arc<AdmittedClaudeSdkBinding>,
        root: Option<sage_project::ProjectRootAuthority>,
        mcp: sage_acp_core::McpAdmission,
        epoch: RuntimeEpoch,
        session_id: SageAgentSessionId,
    ) -> Self {
        Self {
            bridge: None,
            translator: SdkTranslator::default(),
            capabilities: None,
            active: None,
            next_egress_id: 0,
            next_turn_seq: 0,
            pending_session_open: None,
            pending_config: false,
            selected_mode: None,
            sanctioned_mode: None,
            refusal_detail: None,
            deferred: Vec::new(),
            delivery_unknown: false,
            native: None,
            usage: Arc::default(),
            sent: Vec::new(),
            steering: Steering::default(),
            started: None,
            launch: None,
            binding,
            root,
            mcp,
            artifact_stream: Default::default(),
            cwd: None,
            titles: Default::default(),
            epoch,
            session_id,
            held: Default::default(),
            logged_init_tools: false,
        }
    }
}
