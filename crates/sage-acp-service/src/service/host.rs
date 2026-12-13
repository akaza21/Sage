use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_db::database::Database;

use super::AcpService;
pub use crate::error::AcpHostError;
use sage_acp_core::McpAdmission;

pub type HostFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

pub trait AcpHost: Send + Sync + 'static {
    fn service(&self) -> &AcpService;
    fn spawn(&self, task: HostFuture<()>);
    fn open_external_link(&self, url: &str) -> Result<(), AcpHostError>;
    fn retire_preview_owner(&self, owner: &RuntimeOwner) -> bool;
    fn attach_agents_mcp(
        &self,
        database: &Database,
        owner: &RuntimeOwner,
        admission: &mut McpAdmission,
    ) -> Option<McpListenerGuard>;
    fn prepare_browser_mcp(
        &self,
        database: &Database,
        owner: &RuntimeOwner,
    ) -> Option<(McpAdmission, McpListenerGuard)>;
    fn close_browser_tab(&self, label: String) -> HostFuture<Result<(), AcpHostError>>;
    fn close_browser_tab_for_shutdown(&self, label: &str) -> Result<(), AcpHostError>;
    fn quarantine_browser_tab(&self, label: &str);
    fn clear_browser_highlight(&self, label: &str);
    fn emit_browser_agent_control(&self, tab: &str);
}

pub struct McpListenerGuard {
    revoked: Arc<AtomicBool>,
    committed: bool,
}

impl McpListenerGuard {
    pub fn new(revoked: Arc<AtomicBool>) -> Self {
        Self {
            revoked,
            committed: false,
        }
    }

    pub fn commit(&mut self) {
        self.committed = true;
    }
}

impl Drop for McpListenerGuard {
    fn drop(&mut self) {
        if !self.committed {
            self.revoked.store(true, Ordering::SeqCst);
        }
    }
}

pub(super) fn retire_preview(host: Option<&Arc<dyn AcpHost>>, owner: &RuntimeOwner) -> bool {
    host.is_none_or(|host| host.retire_preview_owner(owner))
}

impl AcpService {
    pub fn enable_agents_mcp(&self) {
        self.agents_mcp.store(true, Ordering::Release);
    }

    pub fn enable_artifacts_mcp(&self) {
        self.artifacts_mcp.store(true, Ordering::Release);
    }

    pub fn set_artifacts_notice_sink(&self, sink: crate::artifacts_mcp::ArtifactsNoticeSink) {
        *self
            .artifacts_notice_sink
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(sink);
    }

    pub(super) fn attach_artifacts_mcp(
        &self,
        owner: &RuntimeOwner,
        admission: &mut McpAdmission,
    ) -> Option<McpListenerGuard> {
        if !self.artifacts_mcp.load(Ordering::Acquire) {
            return None;
        }
        let port = Arc::new(crate::artifacts_mcp::StoreArtifactsPort::new(
            self.database.artifacts().clone(),
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            Arc::clone(&self.artifacts_notice_sink),
        ));
        admission.set_artifact_capability(
            Arc::clone(&port) as Arc<dyn sage_acp_core::ArtifactCapability>
        );

        let exe = std::env::current_exe().ok()?.to_str()?.to_owned();
        let host = crate::artifacts_mcp::ArtifactsMcpTcpHost::bind().ok()?;
        let env = host
            .child_env()
            .into_iter()
            .map(|(name, value)| sage_acp_core::McpEnv::new(name, value))
            .collect();
        let descriptor = sage_acp_core::McpServerDescriptor::Stdio {
            name: crate::artifacts_mcp::ARTIFACTS_MCP_SERVER_NAME.to_owned(),
            command: exe,
            args: vec![crate::artifacts_mcp::ARTIFACTS_MCP_BRIDGE_ARG.to_owned()],
            env,
        };
        if admission.push_server(descriptor).is_err() {
            return None;
        }
        let server = Arc::new(crate::artifacts_mcp::ArtifactsMcpServer::new(port));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let db = self.database.clone();
        let live_owner = owner.clone();
        let _ = std::thread::Builder::new()
            .name("sage-artifacts-mcp-host".into())
            .spawn(move || {
                host.serve(server, stop_thread, move || {
                    session_is_alive(&db, &live_owner)
                });
            });
        Some(McpListenerGuard::new(stop))
    }

    pub(super) fn app_host(&self) -> Option<&Arc<dyn AcpHost>> {
        self.host.as_ref()
    }

    pub(super) fn agents_host(&self) -> Option<&Arc<dyn AcpHost>> {
        self.host
            .as_ref()
            .filter(|_| self.agents_mcp.load(Ordering::Acquire))
    }

    pub(super) fn browser_host(&self) -> Option<&Arc<dyn AcpHost>> {
        self.host
            .as_ref()
            .filter(|_| self.browser_enabled.load(Ordering::Acquire))
    }
}

fn session_is_alive(database: &Database, owner: &RuntimeOwner) -> bool {
    match sage_acp_store::browser_mcp_session_state_row(database, owner) {
        Ok(Some((session, Some(epoch)))) => {
            matches!(
                session.as_str(),
                "starting" | "recovering" | "ready" | "active"
            ) && matches!(epoch.as_str(), "starting" | "running")
        }
        Ok(Some((session, None))) => {
            matches!(
                session.as_str(),
                "created" | "starting" | "ready" | "active"
            )
        }
        _ => false,
    }
}
