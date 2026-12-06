use rusqlite::OptionalExtension;

use super::host::McpListenerGuard;
use crate::browser::mcp::transport::BrowserMcpSessionState;
use sage_acp_core::mcp::McpAdmission;
use sage_acp_protocol::scheduler::RuntimeOwner;

pub fn session_state(
    database: &sage_db::database::Database,
    owner: &RuntimeOwner,
) -> BrowserMcpSessionState {
    let row = database
        .connection()
        .query_row(
            "SELECT s.state,e.state FROM agent_sessions s
         LEFT JOIN session_runtime_epochs e ON e.session_id=s.id AND e.runtime_epoch=?4
         WHERE s.project_id=?1 AND s.chat_id=?2 AND s.id=?3",
            rusqlite::params![
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
                owner.session_id.as_str(),
                owner.runtime_epoch.get() as i64
            ],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional();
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
