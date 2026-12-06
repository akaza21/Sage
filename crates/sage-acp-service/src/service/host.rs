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
use crate::mcp::McpAdmission;

pub type HostFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

pub trait AcpHost: Send + Sync + 'static {
    fn service(&self) -> &AcpService;
    fn spawn(&self, task: HostFuture<()>);
    fn open_external_link(&self, url: &str) -> Result<(), String>;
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
    fn close_browser_tab(&self, label: String) -> HostFuture<Result<(), String>>;
    fn close_browser_tab_for_shutdown(&self, label: &str) -> Result<(), String>;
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
    pub fn set_host(&self, host: Arc<dyn AcpHost>) {
        let _ = self.host.set(host);
    }

    pub fn enable_agents_mcp(&self) {
        self.agents_mcp.store(true, Ordering::Release);
    }

    pub(super) fn app_host(&self) -> Option<&Arc<dyn AcpHost>> {
        self.host.get()
    }

    pub(super) fn agents_host(&self) -> Option<&Arc<dyn AcpHost>> {
        self.host
            .get()
            .filter(|_| self.agents_mcp.load(Ordering::Acquire))
    }

    pub(super) fn browser_host(&self) -> Option<&Arc<dyn AcpHost>> {
        self.host
            .get()
            .filter(|_| self.browser_enabled.load(Ordering::Acquire))
    }
}
