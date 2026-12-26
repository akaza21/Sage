use sage_acp_core::{AdapterRuntimeError, MessageFields, OrAdapterError};
use sha2::{Digest, Sha256};

pub(super) fn response_id(value: &serde_json::Value) -> Result<u64, AdapterRuntimeError> {
    value
        .number("id")
        .filter(|id| *id <= i64::MAX as u64)
        .or_frame()
}

pub(crate) fn scoped_permission_id(
    session: &sage_acp_protocol::contract::SageAgentSessionId,
    epoch: sage_acp_protocol::contract::RuntimeEpoch,
    wire: &str,
) -> Result<sage_acp_protocol::intent::ExternalId, AdapterRuntimeError> {
    let session_digest = Sha256::digest(session.as_str().as_bytes());
    let wire_digest = Sha256::digest(wire.as_bytes());
    sage_acp_protocol::intent::ExternalId::new(
        "permissionIntentId",
        format!(
            "standard-acp:{session_digest:x}:{}:{wire_digest:x}",
            epoch.get()
        ),
    )
    .or_frame()
}
