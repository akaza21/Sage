use super::host::McpListenerGuard;
use sage_acp_core::mcp::McpAdmission;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_browser::mcp::transport::BrowserMcpSessionState;

pub fn session_state(
    database: &sage_db::database::Database,
    owner: &RuntimeOwner,
) -> BrowserMcpSessionState {
    let row = sage_acp_store::store::service_queries::browser_mcp_session_state_row(
        &database.connection(),
        owner,
    );
    match row {
        Ok(Some((session, Some(epoch))))
            if matches!(
                session.as_str(),
                "starting" | "recovering" | "ready" | "active"
            ) && matches!(epoch.as_str(), "starting" | "running") =>
        {
            BrowserMcpSessionState::Live
        }
        Ok(Some((session, None)))
            if matches!(
                session.as_str(),
                "created" | "starting" | "ready" | "active"
            ) =>
        {
            BrowserMcpSessionState::Pending
        }
        _ => BrowserMcpSessionState::Ended,
    }
}

impl super::AcpService {
    pub(super) fn prepare_browser_mcp(
        &self,
        owner: &RuntimeOwner,
    ) -> (McpAdmission, Option<McpListenerGuard>) {
        self.browser_host()
            .and_then(|host| host.prepare_browser_mcp(&self.database, owner))
            .map_or_else(
                || (McpAdmission::default(), None),
                |(admission, guard)| (admission, Some(guard)),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    use super::McpListenerGuard;

    #[test]
    fn failed_activation_revokes_the_pending_listener() {
        let revoked = Arc::new(AtomicBool::new(false));
        drop(McpListenerGuard::new(Arc::clone(&revoked)));
        assert!(revoked.load(Ordering::SeqCst));
    }

    #[test]
    fn successful_activation_keeps_the_listener_live() {
        let revoked = Arc::new(AtomicBool::new(false));
        McpListenerGuard::new(Arc::clone(&revoked)).commit();
        assert!(!revoked.load(Ordering::SeqCst));
    }
}
