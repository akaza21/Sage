use sage_core::sync::lock;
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

type PendingUpdates = (
    String,
    String,
    Vec<sage_workbench_store::ChildGenerationRef>,
);

pub type HostFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

pub trait AcpHost: Send + Sync + 'static {
    fn service(&self) -> &AcpService;
    fn spawn(&self, task: HostFuture<()>);
    fn open_external_link(&self, url: &str) -> Result<(), AcpHostError>;
    fn retire_preview_owner(&self, owner: &RuntimeOwner) -> bool;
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

pub(crate) enum InstalledMcpListener {
    RevokeOnly(Arc<AtomicBool>),
    Callback {
        revoked: Arc<AtomicBool>,
        on_stop: Arc<dyn Fn() + Send + Sync>,
    },
    Agents(crate::delegation::mcp_transport::AgentsMcpStopHandle),
    Artifacts(crate::artifacts_mcp::ArtifactsMcpStopHandle),
}

impl InstalledMcpListener {
    pub(crate) fn stop(&self) {
        match self {
            Self::RevokeOnly(revoked) => revoked.store(true, Ordering::SeqCst),
            Self::Callback { revoked, on_stop } => {
                revoked.store(true, Ordering::SeqCst);
                on_stop();
            }
            Self::Agents(handle) => handle.stop(),
            Self::Artifacts(handle) => handle.stop(),
        }
    }

    pub(crate) fn wait_stopped(&self, timeout: std::time::Duration) -> bool {
        match self {
            Self::RevokeOnly(_) | Self::Callback { .. } => true,
            Self::Agents(handle) => handle.wait_stopped(timeout),
            Self::Artifacts(handle) => handle.wait_stopped(timeout),
        }
    }
}

pub struct McpListenerGuard {
    listener: Option<InstalledMcpListener>,
    committed: bool,
}

impl McpListenerGuard {
    pub fn new(revoked: Arc<AtomicBool>) -> Self {
        Self {
            listener: Some(InstalledMcpListener::RevokeOnly(revoked)),
            committed: false,
        }
    }

    pub fn with_stop_callback(
        revoked: Arc<AtomicBool>,
        on_stop: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        Self {
            listener: Some(InstalledMcpListener::Callback { revoked, on_stop }),
            committed: false,
        }
    }

    pub(crate) fn with_agents_handle(
        stop_handle: crate::delegation::mcp_transport::AgentsMcpStopHandle,
    ) -> Self {
        Self {
            listener: Some(InstalledMcpListener::Agents(stop_handle)),
            committed: false,
        }
    }

    pub(crate) fn with_artifacts_handle(
        stop_handle: crate::artifacts_mcp::ArtifactsMcpStopHandle,
    ) -> Self {
        Self {
            listener: Some(InstalledMcpListener::Artifacts(stop_handle)),
            committed: false,
        }
    }

    pub fn commit(&mut self) {
        self.committed = true;
    }

    pub(super) fn take_installed(&mut self) -> Option<InstalledMcpListener> {
        self.committed = true;
        self.listener.take()
    }
}

impl Drop for McpListenerGuard {
    fn drop(&mut self) {
        if !self.committed
            && let Some(listener) = self.listener.take()
        {
            listener.stop();
        }
    }
}

pub(super) fn retire_preview(host: Option<&Arc<dyn AcpHost>>, owner: &RuntimeOwner) -> bool {
    host.is_none_or(|host| host.retire_preview_owner(owner))
}

impl AcpService {
    pub fn delegation(&self) -> &crate::delegation::supervisor_handle::DelegationHandle {
        &self.delegation
    }

    pub fn set_child_runner(&self, runner: Arc<dyn crate::delegation::runner::ChildRunner>) {
        self.delegation.set_runner(runner);
    }

    pub fn set_delegation_notice_sink(
        &self,
        sink: crate::delegation::runner::DelegationNoticeSink,
    ) {
        self.delegation.set_notice_sink(sink);
    }

    pub fn enable_agents_mcp(&self) {
        self.agents_mcp.store(true, Ordering::Release);
    }

    pub fn enable_artifacts_mcp(&self) {
        self.artifacts_mcp.store(true, Ordering::Release);
    }

    pub fn enable_browser_mcp(&self) {
        self.browser_enabled.store(true, Ordering::Release);
    }

    pub fn set_artifacts_notice_sink(&self, sink: crate::artifacts_mcp::ArtifactsNoticeSink) {
        *lock(&self.artifacts_notice_sink) = Some(sink);
    }

    pub(super) fn attach_artifacts_mcp(
        &self,
        owner: &RuntimeOwner,
        admission: &mut McpAdmission,
    ) -> Option<McpListenerGuard> {
        if !self.artifacts_mcp.load(Ordering::Acquire) {
            return None;
        }
        let (db_turn, roots_db, turn_owner) =
            (self.database.clone(), self.database.clone(), owner.clone());
        let port = Arc::new(
            crate::artifacts_mcp::StoreArtifactsPort::new(
                self.database.artifacts().clone(),
                owner.project_id.as_str(),
                owner.chat_id.as_str(),
                Arc::clone(&self.artifacts_notice_sink),
            )
            .with_turn_id_resolver(Arc::new(move || {
                sage_acp_store::latest_active_turn_for_chat(
                    &db_turn,
                    turn_owner.project_id.as_str(),
                    turn_owner.chat_id.as_str(),
                )
                .ok()
                .flatten()
                .map(|(_, _, _, id)| id)
            }))
            .with_roots_resolver(Arc::new(move |pid| {
                sage_workbench_store::ProjectRegistryStore::root_records(&roots_db, pid)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|r| (r.id, r.absolute_path))
                    .collect()
            })),
        );
        admission.set_artifact_capability(
            Arc::clone(&port) as Arc<dyn sage_acp_core::ArtifactCapability>
        );

        let host = crate::artifacts_mcp::ArtifactsMcpTcpHost::bind().ok()?;
        push_bridge(
            admission,
            crate::artifacts_mcp::ARTIFACTS_MCP_SERVER_NAME,
            crate::artifacts_mcp::ARTIFACTS_MCP_BRIDGE_ARG,
            host.child_env(),
        )?;
        let server = Arc::new(crate::artifacts_mcp::ArtifactsMcpServer::new(port));
        let stop = Arc::new(AtomicBool::new(false));
        let stop_handle = host.stop_handle(Arc::clone(&stop));
        let serve_handle = stop_handle.clone();
        let db = self.database.clone();
        let live_owner = owner.clone();
        if std::thread::Builder::new()
            .name("sage-artifacts-mcp-host".into())
            .spawn(move || {
                host.serve_with_handle(server, serve_handle, move || {
                    session_is_alive(&db, &live_owner)
                });
            })
            .is_ok()
        {
            stop_handle.mark_spawned();
        }
        Some(McpListenerGuard::with_artifacts_handle(stop_handle))
    }

    pub fn try_attach_agents_mcp(
        &self,
        owner: &RuntimeOwner,
        access_mode: Arc<
            dyn Fn() -> sage_acp_protocol::access_mode::SessionAccessMode + Send + Sync,
        >,
        admission: &mut McpAdmission,
    ) -> Option<McpListenerGuard> {
        if !self.agents_mcp.load(Ordering::Acquire) || self.delegation.runner().is_none() {
            return None;
        }
        let db_active = self.database.clone();
        let owner_active = owner.clone();
        let port = Arc::new(crate::delegation::port::ServiceAgentsPort::new(
            self.database.clone(),
            owner.clone(),
            self.delegation.clone(),
            access_mode,
            Arc::new(move || session_is_alive(&db_active, &owner_active)),
            sage_core::rt::handle().clone(),
        ));
        let server = Arc::new(crate::delegation::mcp::AgentsMcpServer::new(port));
        admission
            .set_agents_capability(Arc::clone(&server) as Arc<dyn sage_acp_core::AgentsCapability>);

        let host = crate::delegation::mcp_transport::AgentsMcpTcpHost::bind().ok()?;
        push_bridge(
            admission,
            sage_acp_core::AGENTS_MCP_SERVER_NAME,
            crate::delegation::AGENTS_MCP_BRIDGE_ARG,
            host.child_env(),
        )?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_handle = host.stop_handle(Arc::clone(&stop));
        let serve_handle = stop_handle.clone();
        let db = self.database.clone();
        let live_owner = owner.clone();
        if std::thread::Builder::new()
            .name("sage-agents-mcp-host".into())
            .spawn(move || {
                host.serve_with_handle(server, serve_handle, move || {
                    session_is_alive(&db, &live_owner)
                });
            })
            .is_ok()
        {
            stop_handle.mark_spawned();
        }
        Some(McpListenerGuard::with_agents_handle(stop_handle))
    }

    #[cfg(any(test, debug_assertions, feature = "test-support"))]
    pub fn dispatch_with_subagent_updates<T, E>(
        &self,
        intent: sage_acp_runtime::HostPromptIntent,
        send: impl FnOnce(sage_acp_runtime::HostPromptIntent) -> Result<T, E>,
    ) -> Result<T, E> {
        self.with_user_turn_subagent_updates(intent, send)
    }

    pub(super) fn with_user_turn_subagent_updates<T, E>(
        &self,
        mut intent: sage_acp_runtime::HostPromptIntent,
        send: impl FnOnce(sage_acp_runtime::HostPromptIntent) -> Result<T, E>,
    ) -> Result<T, E> {
        intent.command.prompt =
            super::cut_off_turn::attach_cut_off_turn(&self.database, &intent.command);
        let pending = self.prepare_user_turn_subagent_updates(&mut intent);
        let outcome = send(intent)?;
        self.commit_user_turn_subagent_updates(pending);
        Ok(outcome)
    }

    pub(super) fn prepare_user_turn_subagent_updates(
        &self,
        intent: &mut sage_acp_runtime::HostPromptIntent,
    ) -> Option<PendingUpdates> {
        if intent
            .command
            .client_intent_id
            .as_str()
            .starts_with("wake-")
        {
            return None;
        }
        let runner = self.delegation.runner()?;
        let project_id = intent.command.owner.project_id.as_str().to_owned();
        let chat_id = intent.command.owner.chat_id.as_str().to_owned();
        let (augmented, refs) = crate::delegation::wake::prepare_pending_subagent_updates(
            &self.database,
            Some(runner.as_ref()),
            &project_id,
            &chat_id,
            intent.command.prompt.clone(),
        )?;
        intent.command.prompt = augmented;
        Some((project_id, chat_id, refs))
    }

    pub(super) fn commit_user_turn_subagent_updates(&self, pending: Option<PendingUpdates>) {
        if let Some((project_id, chat_id, refs)) = pending {
            let _ = crate::delegation::wake::commit_pending_subagent_updates(
                &self.database,
                &project_id,
                &chat_id,
                &refs,
            );
        }
    }

    pub(super) fn app_host(&self) -> Option<&Arc<dyn AcpHost>> {
        self.host.as_ref()
    }

    pub fn browser_host(&self) -> Option<&Arc<dyn AcpHost>> {
        self.host
            .as_ref()
            .filter(|_| self.browser_enabled.load(Ordering::Acquire))
    }
}

fn push_bridge(
    admission: &mut McpAdmission,
    name: &str,
    argument: &str,
    env: Vec<(String, String)>,
) -> Option<()> {
    let descriptor = sage_acp_core::McpServerDescriptor::Stdio {
        name: name.to_owned(),
        command: std::env::current_exe().ok()?.to_str()?.to_owned(),
        args: vec![argument.to_owned()],
        env: env
            .into_iter()
            .map(|(name, value)| sage_acp_core::McpEnv::new(name, value))
            .collect(),
    };
    admission.push_server(descriptor).ok()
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
