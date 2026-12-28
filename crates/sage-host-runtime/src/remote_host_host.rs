//! Headless `AcpHost` implementation and remote-agent Browser MCP bridge for `sage-host`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, PoisonError};

use sage_acp_core::McpAdmission;
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::{AcpHost, AcpHostError, AcpService, HostFuture, McpListenerGuard};
use sage_browser::{BrowserMcpServer, BrowserMcpSessionState, BrowserMcpTcpHost};
use sage_db::database::Database;
use sage_host_protocol::event::{BrowserTabLifecycleAction as TabAction, HostEvent};

use crate::local_engine::RemoteBrowserState;
use crate::remote_browser_bridge::{HeadlessHostHandle, RemoteBrowserBridge};

pub use crate::external_url::validate_external_url;

pub struct HeadlessAcpHost {
    service: OnceLock<Arc<AcpService>>,
    tokio: tokio::runtime::Handle,
    emit: Arc<dyn Fn(HostEvent) + Send + Sync>,
    remote_browser: Arc<RemoteBrowserState>,
}

impl HeadlessAcpHost {
    pub(crate) fn with_browser_state(
        tokio: tokio::runtime::Handle,
        emit: Arc<dyn Fn(HostEvent) + Send + Sync>,
        remote_browser: Arc<RemoteBrowserState>,
    ) -> Self {
        Self {
            service: OnceLock::new(),
            tokio,
            emit,
            remote_browser,
        }
    }

    pub fn new(tokio: tokio::runtime::Handle, emit: Arc<dyn Fn(HostEvent) + Send + Sync>) -> Self {
        Self::with_browser_state(tokio, emit, Arc::default())
    }

    pub fn bind_service(&self, service: Arc<AcpService>) {
        let _ = self.service.set(service);
    }

    fn emit_tab(&self, action: TabAction) {
        (self.emit)(HostEvent::BrowserTabLifecycle { action });
    }
}

impl AcpHost for HeadlessAcpHost {
    fn service(&self) -> &AcpService {
        self.service
            .get()
            .expect("HeadlessAcpHost::service() called before AcpService was bound")
    }

    fn spawn(&self, task: HostFuture<()>) {
        self.tokio.spawn(task);
    }

    fn open_external_link(&self, url: &str) -> Result<(), AcpHostError> {
        let validated = validate_external_url(url)?;
        (self.emit)(HostEvent::OpenExternalUrl { url: validated });
        Ok(())
    }

    fn retire_preview_owner(&self, _owner: &RuntimeOwner) -> bool {
        false
    }

    fn prepare_browser_mcp(
        &self,
        database: &Database,
        owner: &RuntimeOwner,
    ) -> Option<(McpAdmission, McpListenerGuard)> {
        let tcp_host = BrowserMcpTcpHost::bind().ok()?;
        let exe = std::env::current_exe().ok()?.to_str()?.to_owned();
        let now_ms = u64::try_from(sage_core::time::now_millis()).ok()?;
        let sid = owner.session_id.as_str().to_owned();
        let bridge = RemoteBrowserBridge {
            host: Arc::new(HeadlessHostHandle {
                service: Arc::clone(self.service.get()?),
                tokio: self.tokio.clone(),
                emit: Arc::clone(&self.emit),
                remote_browser: Arc::clone(&self.remote_browser),
            }),
            owner: owner.clone(),
            open_tab_authority: None,
        };
        let (mut server, token) = BrowserMcpServer::issue_for_session(bridge, sid.clone(), now_ms);
        let admission =
            McpAdmission::browser_stdio(exe, tcp_host.child_environment(&sid, token)).ok()?;
        let revoked = Arc::new(AtomicBool::new(false));
        let (stop_flag, db, live_owner) = (Arc::clone(&revoked), database.clone(), owner.clone());
        std::thread::Builder::new()
            .name("sage-remote-browser-mcp".into())
            .spawn(move || {
                let _ = tcp_host.serve(&mut server, &sid, move || {
                    if stop_flag.load(Ordering::Acquire) {
                        BrowserMcpSessionState::Ended
                    } else {
                        sage_acp_service::browser_mcp_session_state(&db, &live_owner)
                    }
                });
            })
            .ok()?;
        Some((admission, McpListenerGuard::new(revoked)))
    }

    fn close_browser_tab(&self, label: String) -> HostFuture<Result<(), AcpHostError>> {
        let emit = Arc::clone(&self.emit);
        let remote_browser = Arc::clone(&self.remote_browser);
        Box::pin(async move {
            remote_browser
                .browser_tabs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|t| t.tab_label != label);
            emit(HostEvent::BrowserTabLifecycle {
                action: TabAction::CloseTab { label },
            });
            Ok(())
        })
    }

    fn close_browser_tab_for_shutdown(&self, label: &str) -> Result<(), AcpHostError> {
        self.remote_browser
            .browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|t| t.tab_label != label);
        self.emit_tab(TabAction::CloseTabForShutdown {
            label: label.to_owned(),
        });
        Ok(())
    }

    fn quarantine_browser_tab(&self, label: &str) {
        self.remote_browser
            .browser_tabs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|t| t.tab_label != label);
        self.emit_tab(TabAction::QuarantineTab {
            label: label.to_owned(),
        });
    }

    fn clear_browser_highlight(&self, label: &str) {
        self.emit_tab(TabAction::ClearHighlight {
            label: label.to_owned(),
        });
    }

    fn emit_browser_agent_control(&self, tab: &str) {
        self.emit_tab(TabAction::EmitAgentControl {
            tab: tab.to_owned(),
        });
    }
}
