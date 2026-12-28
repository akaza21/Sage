//! The highest access that each connected computer may ask for.

use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_core::sync::lock;
use sage_host_protocol::rpc::HostRpcError;

use crate::local_engine::LocalHostEngine;

impl LocalHostEngine {
    pub(crate) fn limit_access_of(&self, client_id: &str, limit: Option<SessionAccessMode>) {
        let mut limits = lock(&self.inner.access_limits);
        match limit {
            Some(limit) => limits.insert(client_id.to_owned(), limit),
            None => limits.remove(client_id),
        };
    }

    pub(crate) fn access_limit_of(&self, client_id: &str) -> Option<SessionAccessMode> {
        lock(&self.inner.access_limits).get(client_id).copied()
    }
}

pub(crate) fn enforce_max_access_mode(
    engine: &LocalHostEngine,
    client_id: &str,
    requested: SessionAccessMode,
) -> Result<(), HostRpcError> {
    if let Some(cap) = engine.access_limit_of(client_id)
        && sage_acp_service::access_rank(requested) > sage_acp_service::access_rank(cap)
    {
        return Err(HostRpcError::PermissionDenied {
            message: format!(
                "requested access mode '{}' exceeds host cap '{}'",
                requested.label(),
                cap.label()
            ),
        });
    }
    Ok(())
}
