use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_service::{AcpHost, AcpHostError, AcpService, HostFuture, McpListenerGuard};
use sage_db::database::Database;
use tauri::{AppHandle, Emitter, Manager};

use crate::{browser::BrowserState, state::AppState};
use sage_acp_core::McpAdmission;

pub(crate) struct AppAcpHost(pub(crate) AppHandle);

impl AcpHost for AppAcpHost {
    fn service(&self) -> &AcpService {
        &self.0.state::<AppState>().inner().acp
    }

    fn spawn(&self, task: HostFuture<()>) {
        tauri::async_runtime::spawn(task);
    }

    fn open_external_link(&self, url: &str) -> Result<(), AcpHostError> {
        crate::browser::open_external_link(url).map_err(AcpHostError::Failed)
    }

    fn retire_preview_owner(&self, owner: &RuntimeOwner) -> bool {
        crate::commands::project::app_preview::retire_preview_runtime_owner(owner).is_ok()
    }

    fn attach_agents_mcp(
        &self,
        database: &Database,
        owner: &RuntimeOwner,
        admission: &mut McpAdmission,
    ) -> Option<McpListenerGuard> {
        super::delegation::host::attach_agents_mcp(&self.0, database, owner, admission)
    }

    #[cfg(windows)]
    fn prepare_browser_mcp(
        &self,
        database: &Database,
        owner: &RuntimeOwner,
    ) -> Option<(McpAdmission, McpListenerGuard)> {
        browser_mcp::prepare(&self.0, database, owner)
    }

    #[cfg(not(windows))]
    fn prepare_browser_mcp(
        &self,
        _database: &Database,
        _owner: &RuntimeOwner,
    ) -> Option<(McpAdmission, McpListenerGuard)> {
        None
    }

    fn close_browser_tab(&self, label: String) -> HostFuture<Result<(), AcpHostError>> {
        let app = self.0.clone();
        Box::pin(async move {
            let state = app.state::<BrowserState>();
            crate::browser::lifecycle::browser_close(app.clone(), state, label)
                .await
                .map_err(AcpHostError::Failed)
        })
    }

    #[cfg(windows)]
    fn close_browser_tab_for_shutdown(&self, label: &str) -> Result<(), AcpHostError> {
        self.0
            .state::<BrowserState>()
            .close_for_shutdown(label)
            .map_err(AcpHostError::Failed)
    }

    #[cfg(not(windows))]
    fn close_browser_tab_for_shutdown(&self, _label: &str) -> Result<(), AcpHostError> {
        Err(AcpHostError::TabUnavailable)
    }

    fn quarantine_browser_tab(&self, label: &str) {
        self.0
            .state::<BrowserState>()
            .quarantine_failed_close(label);
    }

    #[cfg(windows)]
    fn clear_browser_highlight(&self, label: &str) {
        if let Some(webview) = self.0.state::<BrowserState>().webview_for_tab(label) {
            std::thread::spawn(move || {
                crate::browser::devtools::clear_agent_highlight(&webview);
            });
        }
    }

    #[cfg(not(windows))]
    fn clear_browser_highlight(&self, _label: &str) {}

    fn emit_browser_agent_control(&self, tab: &str) {
        let _ = self.0.emit_to(
            "main",
            "browser:agent-control",
            serde_json::json!({ "tabId": tab }),
        );
    }
}

#[cfg(windows)]
mod browser_mcp {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{SystemTime, UNIX_EPOCH},
    };

    use sage_acp_protocol::scheduler::RuntimeOwner;
    use sage_acp_service::{McpListenerGuard, browser_mcp_session_state};
    use sage_db::database::Database;
    use tauri::{AppHandle, Manager};

    use crate::{
        acp::{
            browser::session_capability::SessionBrowserCapability,
            browser_operation::ServiceBrowserOperationObserver,
        },
        state::AppState,
    };
    use sage_acp_core::McpAdmission;
    use sage_browser::{BrowserMcpPipeHost, BrowserMcpServer, BrowserMcpSessionState};

    pub(super) fn prepare(
        app: &AppHandle,
        database: &Database,
        owner: &RuntimeOwner,
    ) -> Option<(McpAdmission, McpListenerGuard)> {
        let host = BrowserMcpPipeHost::bind().ok()?;
        let command = std::env::current_exe().ok()?.to_str()?.to_owned();
        let port = SessionBrowserCapability::new(
            app.clone(),
            owner.project_id.clone(),
            owner.chat_id.clone(),
            owner.session_id.clone(),
        );
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|time| u64::try_from(time.as_millis()).ok())
            .unwrap_or_default();
        let (mut server, token) =
            BrowserMcpServer::issue_for_session(port, owner.session_id.as_str().to_owned(), now);
        let settings = app.state::<AppState>().settings.clone();
        server.set_developer_tools(Box::new(move || {
            settings.browser_developer_mode().unwrap_or(false)
        }));
        server.set_operation_observer(Box::new(ServiceBrowserOperationObserver::new(
            app.clone(),
            owner.clone(),
        )));
        let artifact_capability: Arc<dyn sage_acp_core::ArtifactCapability> = Arc::new(
            crate::acp::artifacts::SessionArtifactCapability::new(app.clone(), owner),
        );
        server.set_artifact_capability(Arc::clone(&artifact_capability));
        let environment = host.child_environment(owner.session_id.as_str(), token);
        let mut admission = McpAdmission::browser_stdio(command, environment).ok()?;
        admission.set_artifact_capability(artifact_capability);
        let database = database.clone();
        let listener_owner = owner.clone();
        let revoked = Arc::new(AtomicBool::new(false));
        let listener_revoked = Arc::clone(&revoked);
        let session_id = owner.session_id.clone();
        let name = format!(
            "sage-browser-mcp-{}",
            &session_id.as_str()[..session_id.as_str().len().min(16)]
        );
        std::thread::Builder::new()
            .name(name)
            .spawn(move || {
                let last_live = std::cell::Cell::new(None::<std::time::Instant>);
                let _ = host.serve(&mut server, session_id.as_str(), || {
                    if listener_revoked.load(Ordering::Acquire) {
                        return BrowserMcpSessionState::Ended;
                    }
                    if last_live
                        .get()
                        .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(1))
                    {
                        return BrowserMcpSessionState::Live;
                    }
                    let state = browser_mcp_session_state(&database, &listener_owner);
                    if state == BrowserMcpSessionState::Live {
                        last_live.set(Some(std::time::Instant::now()));
                    } else {
                        last_live.set(None);
                    }
                    state
                });
            })
            .ok()?;
        Some((admission, McpListenerGuard::new(revoked)))
    }
}
