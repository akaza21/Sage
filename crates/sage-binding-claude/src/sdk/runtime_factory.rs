use std::{collections::BTreeMap, sync::Arc};

use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};

use super::{
    super::{
        admission::AdmittedClaudeSdkBinding, runtime_translate::SdkTranslator,
        title_request::ClaudeTitleState,
    },
    ClaudeSdkRuntime, Steering,
};
use sage_acp_core::{AdapterRuntimeError, NativeRuntime, RuntimeFactory};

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
        self.binding
            .revalidate()
            .map_err(|_| AdapterRuntimeError::LaunchUnavailable)?;
        let usage = Arc::new(sage_acp_protocol::usage::UsageCell::default());
        if let Some(snapshot) = super::super::known_usage(&self.binding) {
            usage.replace(snapshot);
        }
        Ok(NativeRuntime::new(ClaudeSdkRuntime {
            bridge: None,
            translator: SdkTranslator::default(),
            capabilities: None,
            active: None,
            denials: BTreeMap::new(),
            next_denial_sequence: 0,
            next_egress_id: 0,
            next_turn_seq: 0,
            pending_session_open: None,
            pending_config: false,
            selected_mode: None,
            sanctioned_mode: None,
            refusal_detail: None,
            deferred: Vec::new(),
            delivery_unknown: None,
            native: None,
            usage,
            sent: Vec::new(),
            steering: Steering::default(),
            started: None,
            launch: None,
            binding: self.binding,
            root: Some(self.root),
            mcp: self.mcp,
            artifact_stream: sage_acp_core::ArtifactStreamTracker::default(),
            cwd: None,
            titles: ClaudeTitleState::default(),
            epoch: runtime_epoch,
            session_id,
            held: sage_acp_core::HeldOutput::default(),
            logged_init_tools: false,
        }))
    }
}
