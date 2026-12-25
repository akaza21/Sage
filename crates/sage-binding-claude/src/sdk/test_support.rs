use sage_acp_core::LaunchableRuntime;
use sage_acp_protocol::contract::SageAgentSessionId;

use super::runtime::fixture;
pub use fixture::{Mapper, frame};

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
