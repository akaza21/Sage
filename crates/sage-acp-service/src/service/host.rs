use sage_core::sync::lock;
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, atomic::Ordering},
};

use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_db::database::Database;

use sage_acp_core::McpAdmission;
use sage_browser::BrowserMcpSessionState;
use sage_workbench_store::{ChildGenerationRef, commit_attached_updates};

use super::{AcpService, browser_mcp::session_state};
use crate::artifacts_mcp::{
    ARTIFACTS_MCP_BRIDGE, ArtifactsMcpServer, ArtifactsNoticeSink, StoreArtifactsPort,
};
use crate::delegation::{
    mcp::AgentsMcpServer,
    mcp_transport::AGENTS_MCP_BRIDGE,
    port::ServiceAgentsPort,
    runner::{ChildRunner, DelegationNoticeSink},
    supervisor_handle::DelegationHandle,
    wake::prepare_pending_subagent_updates,
};
pub use crate::error::AcpHostError;
use crate::mcp_tcp::{LoopbackMcpListener, McpBridge, McpStopHandle};

type PendingUpdates = (RuntimeOwner, Vec<ChildGenerationRef>);

pub type HostFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

pub trait AcpHost: Send + Sync + 'static {
    fn service(&self) -> &AcpService;
    fn spawn(&self, task: HostFuture<()>);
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

/// Stops an agent's listener unless its session was committed.
pub struct McpListenerGuard(Option<McpStopHandle>);

impl McpListenerGuard {
    pub fn new(stop: McpStopHandle) -> Self {
        Self(Some(stop))
    }

    pub(super) fn commit(&mut self) -> Option<McpStopHandle> {
        self.0.take()
    }
}

impl Drop for McpListenerGuard {
    fn drop(&mut self) {
        if let Some(stop) = &self.0 {
            stop.stop();
        }
    }
}

pub(super) fn retire_preview(host: Option<&Arc<dyn AcpHost>>, owner: &RuntimeOwner) -> bool {
    host.is_none_or(|host| host.retire_preview_owner(owner))
}

impl AcpService {
    pub fn delegation(&self) -> &DelegationHandle {
        &self.delegation
    }

    pub fn set_child_runner(&self, runner: Arc<dyn ChildRunner>) {
        self.delegation.set_runner(runner);
    }

    pub fn set_delegation_notice_sink(&self, sink: DelegationNoticeSink) {
        self.delegation.set_notice_sink(sink);
    }

    pub fn enable_agents_mcp(&self) {
        self.agents_mcp.store(true, Ordering::Release);
    }

    pub fn enable_artifacts_mcp(&self) {
        self.artifacts_mcp.store(true, Ordering::Release);
    }

    pub fn set_artifacts_notice_sink(&self, sink: ArtifactsNoticeSink) {
        *lock(&self.artifacts_notice_sink) = Some(sink);
    }

    fn session_liveness(&self, owner: &RuntimeOwner) -> impl Fn() -> bool + Send + Sync + use<> {
        let (database, owner) = (self.database.clone(), owner.clone());
        move || session_state(&database, &owner) != BrowserMcpSessionState::Ended
    }

    pub(super) fn attach_artifacts_mcp(
        &self,
        owner: &RuntimeOwner,
        admission: &mut McpAdmission,
    ) -> Option<McpListenerGuard> {
        if !self.artifacts_mcp.load(Ordering::Acquire) {
            return None;
        }
        let port = Arc::new(StoreArtifactsPort::new(
            self.database.artifacts().clone(),
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            Arc::clone(&self.artifacts_notice_sink),
        ));
        admission.set_artifact_capability(port.clone());
        let server = Arc::new(ArtifactsMcpServer::new(port));
        let is_alive = self.session_liveness(owner);
        listen(&ARTIFACTS_MCP_BRIDGE, admission, move |listener| {
            server.serve(listener, is_alive);
        })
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
        let server = Arc::new(AgentsMcpServer::new(ServiceAgentsPort::new(
            self.database.clone(),
            owner.clone(),
            self.delegation.clone(),
            access_mode,
            Arc::new(self.session_liveness(owner)),
            sage_core::rt::handle().clone(),
        )));
        admission.set_agents_capability(server.clone());
        let is_alive = self.session_liveness(owner);
        listen(&AGENTS_MCP_BRIDGE, admission, move |listener| {
            server.serve(listener, is_alive);
        })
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
        let owner = &intent.command.owner;
        let (augmented, children) = prepare_pending_subagent_updates(
            &self.database,
            runner.as_ref(),
            owner.project_id.as_str(),
            owner.chat_id.as_str(),
            intent.command.prompt.clone(),
        )?;
        intent.command.prompt = augmented;
        Some((intent.command.owner.clone(), children))
    }

    pub(super) fn commit_user_turn_subagent_updates(&self, pending: Option<PendingUpdates>) {
        if let Some((owner, children)) = pending {
            let (project, chat) = (owner.project_id.as_str(), owner.chat_id.as_str());
            let _ = commit_attached_updates(&self.database, project, chat, &children);
        }
    }

    pub(super) fn browser_host(&self) -> Option<&Arc<dyn AcpHost>> {
        self.host
            .as_ref()
            .filter(|_| self.browser_enabled.load(Ordering::Acquire))
    }
}

fn listen(
    bridge: &'static McpBridge,
    admission: &mut McpAdmission,
    serve: impl FnOnce(LoopbackMcpListener) + Send + 'static,
) -> Option<McpListenerGuard> {
    let listener = LoopbackMcpListener::bind(bridge).ok()?;
    let command = std::env::current_exe().ok()?.to_str()?.to_owned();
    admission.push_server(listener.descriptor(command)).ok()?;
    let guard = McpListenerGuard::new(listener.stop_handle());
    let _ = std::thread::Builder::new()
        .name(format!("{}-mcp-host", bridge.name))
        .spawn(move || serve(listener));
    Some(guard)
}
