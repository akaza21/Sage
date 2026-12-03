use std::{collections::BTreeMap, sync::Arc};

use sage_acp_protocol::contract::{RuntimeEpoch, SageAgentSessionId};

use super::{
    super::{
        admission::AdmittedClaudeSdkBinding, runtime_translate::SdkTranslator,
        title_request::ClaudeTitleState,
    },
    ClaudeSdkRuntime, Steering,
};
use crate::acp::bindings::{
    adapter::AdapterRuntimeError,
    runtime::{NativeRuntime, RuntimeFactory},
};

pub(crate) struct ClaudeSdkRuntimeFactory {
    pub(crate) binding: Arc<AdmittedClaudeSdkBinding>,
    pub(crate) root: crate::project_registry::ProjectRootAuthority,
    pub(crate) mcp: crate::acp::mcp::McpAdmission,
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
            refusal_detail: None,
            deferred: Vec::new(),
            delivery_unknown: None,
            native: None,
            usage: Arc::default(),
            sent: Vec::new(),
            steering: Steering::default(),
            started: None,
            launch: None,
            binding: self.binding,
            root: Some(self.root),
            mcp: self.mcp,
            artifact_stream: crate::acp::artifacts::ArtifactStreamTracker::default(),
            cwd: None,
            titles: ClaudeTitleState::default(),
            epoch: runtime_epoch,
            session_id,
        }))
    }
}
