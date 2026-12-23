use std::{ffi::OsString, path::Path};

use sage_acp_core::{AdapterRuntimeError, LaunchableRuntime, NativeRpcReply, Prompt};
use sage_acp_protocol::{contract::SageAgentSessionId, session_control::SessionControl};
use serde_json::Value;

pub use super::bridge::fixture::{SESSION, success};
use super::{
    bridge::{BridgeCommand, SdkBridge, fixture::initialized},
    launch::SessionLaunch,
    runtime::fixture,
    transcript,
};
pub use fixture::{Mapper, frame};

pub const MAX_ENTRIES: usize = transcript::MAX_ENTRIES;
pub const MAX_LINE_BYTES: usize = transcript::MAX_LINE_BYTES;
pub const MAX_TOTAL_BYTES: u64 = transcript::MAX_TOTAL_BYTES;

pub fn runtime_at(native_root: &str) -> impl LaunchableRuntime {
    fixture::runtime_at(native_root)
}

pub fn ready() -> (impl LaunchableRuntime, String) {
    let runtime = fixture::ready();
    let session = runtime.launch_session().to_owned();
    (runtime, session)
}

pub fn ready_for(session_id: SageAgentSessionId, external_session: &str) -> impl LaunchableRuntime {
    fixture::ready_for(session_id, external_session)
}

pub fn session_args(
    session_id: &str,
    rewind_at: Option<String>,
    config: &Path,
) -> Result<Vec<OsString>, AdapterRuntimeError> {
    SessionLaunch {
        session_id: session_id.into(),
        resume: true,
        model: None,
        rewind_at,
    }
    .session_args(Some(config))
}

pub struct Bridge(SdkBridge);

impl Bridge {
    pub fn prompted(prompt: &Prompt, message_id: &str) -> Self {
        let mut bridge = initialized();
        bridge
            .outbound(BridgeCommand::Prompt {
                client_request_id: "3".into(),
                prompt,
                capabilities: None,
                message_id: Some(message_id),
            })
            .unwrap();
        Self(bridge)
    }

    pub fn session_control(&mut self, control: &SessionControl) -> Value {
        self.0.session_control(control).unwrap()
    }

    pub fn native(&mut self, frame: &Value) -> NativeRpcReply {
        self.0.inbound(frame).unwrap().native.unwrap()
    }

    pub fn controlling(&self) -> bool {
        self.0.controlling()
    }
}
