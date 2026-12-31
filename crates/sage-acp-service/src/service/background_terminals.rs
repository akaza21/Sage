use std::collections::HashSet;
use std::sync::Arc;

use super::AcpService;
use crate::service::runtime_slot::RuntimeSlotError;
use sage_acp_core::{
    BackgroundTerminal, NativeRpcIntent, NativeRpcReply, NativeRpcRequest, TerminalAction,
};
use sage_acp_protocol::{
    contract::{SageChatId, SageProjectId},
    scheduler::RuntimeOwner,
};
use sage_acp_runtime::HostError;
use sage_core::sync::lock;
use sage_terminal::{TerminalError, TerminalHandle, TerminalScope, TerminalSessionPort};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalsError {
    Stale,
    Rejected,
    RecoveryRequired,
}

impl AcpService {
    /// Attaches the shared `TerminalSessionPort` so idle sweeps, chat/project closes, and service
    /// shutdown release exited or orphaned terminal shells and scrollback buffers (`#1438`).
    pub fn attach_terminal_port(&self, port: Arc<TerminalSessionPort>) {
        *lock(&self.terminal_port) = Some(port);
    }

    pub fn terminal_port(&self) -> Option<Arc<TerminalSessionPort>> {
        lock(&self.terminal_port).clone()
    }

    pub fn background_terminals(
        &self,
        owner: RuntimeOwner,
        action: TerminalAction,
    ) -> Result<Vec<BackgroundTerminal>, TerminalsError> {
        let list = action == TerminalAction::List;
        let Ok(host) = self.host_for(&owner) else {
            return absent_runtime(&action);
        };
        let request = NativeRpcRequest::BackgroundTerminals(action);
        terminals_reply(list, self.native_rpc(&owner, &host, request, true))
    }

    /// Stops all native agent-spawned background terminals owned by `owner` when its runtime is
    /// live and advertises `native_background_terminals`. Returns `Ok(true)` if stopped.
    pub fn stop_owner_background_terminals(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<bool, TerminalsError> {
        if !self
            .session_capabilities(owner)
            .is_some_and(|capabilities| capabilities.native_background_terminals)
        {
            return Ok(false);
        }
        let host = match self.host_for(owner) {
            Ok(host) => host,
            Err(RuntimeSlotError::Recovery) => return Err(TerminalsError::RecoveryRequired),
            Err(_) => return Ok(false),
        };
        match host.native_rpc(NativeRpcIntent {
            owner: owner.clone(),
            request: NativeRpcRequest::BackgroundTerminals(TerminalAction::StopAll),
        }) {
            Ok(NativeRpcReply::TerminalsStopped | NativeRpcReply::BackgroundTerminals(_)) => {
                Ok(true)
            }
            Ok(NativeRpcReply::Rejected) | Err(HostError::Intent | HostError::State) => {
                Err(TerminalsError::Rejected)
            }
            Err(HostError::Unavailable | HostError::Closed) => Ok(false),
            Ok(_) | Err(_) => Err(TerminalsError::RecoveryRequired),
        }
    }

    /// Stops native agent-spawned background terminals across every live lane matching `(project, chat)`.
    pub fn stop_chat_background_terminals(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
    ) -> usize {
        self.stop_background_terminals_where(|owner| {
            &owner.project_id == project && &owner.chat_id == chat
        })
    }

    /// Stops native agent-spawned background terminals across every live lane owned by `project`.
    pub fn stop_project_background_terminals(&self, project: &SageProjectId) -> usize {
        self.stop_background_terminals_where(|owner| &owner.project_id == project)
    }

    /// Stops native agent-spawned background terminals across all live lanes (used during shutdown).
    pub fn stop_all_background_terminals(&self) -> usize {
        self.stop_background_terminals_where(|_| true)
    }

    /// Releases a single exited `sage-terminal` shell & its scrollback buffer, leaving live shells untouched.
    pub fn release_exited_terminal(
        &self,
        scope: &TerminalScope,
        handle: TerminalHandle,
    ) -> Result<bool, TerminalError> {
        let Some(port) = self.terminal_port() else {
            return Ok(false);
        };
        port.release_exited_session(scope, handle)
    }

    /// Reaps every already-exited `sage-terminal` shell & releases its scrollback buffer (`#1438`).
    pub fn reap_exited_terminals(&self) -> usize {
        let Some(port) = self.terminal_port() else {
            return 0;
        };
        port.reap_exited_sessions().unwrap_or(0)
    }

    /// Retains only `sage-terminal` shells belonging to `live_projects`, terminating closed projects' shells.
    pub fn retain_terminal_projects(
        &self,
        live_projects: &HashSet<SageProjectId>,
    ) -> Result<usize, TerminalError> {
        let Some(port) = self.terminal_port() else {
            return Ok(0);
        };
        port.retain_projects(live_projects)
    }

    /// Releases native background terminals and `sage-terminal` shells owned by a closed chat.
    pub fn release_chat_terminals(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
    ) -> Result<(), TerminalError> {
        let _ = self.stop_chat_background_terminals(project, chat);
        let Some(port) = self.terminal_port() else {
            return Ok(());
        };
        port.close_chat(project, chat)?;
        let _ = port.reap_exited_sessions();
        Ok(())
    }

    /// Releases native background terminals and `sage-terminal` shells owned by a closed project.
    pub fn release_project_terminals(&self, project: &SageProjectId) -> Result<(), TerminalError> {
        let _ = self.stop_project_background_terminals(project);
        let Some(port) = self.terminal_port() else {
            return Ok(());
        };
        port.close_project(project)
    }

    pub(crate) fn shutdown_terminal_port(&self) -> bool {
        let Some(port) = self.terminal_port() else {
            return true;
        };
        port.shutdown().is_ok()
    }

    pub(crate) fn terminal_resource_counts(&self) -> (usize, usize) {
        let Some(port) = self.terminal_port() else {
            return (0, 0);
        };
        let sessions = port.active_session_count().unwrap_or(0);
        let buffered_bytes = port.total_buffered_output_bytes().unwrap_or(0);
        (sessions, buffered_bytes)
    }

    fn stop_background_terminals_where(&self, matches: impl Fn(&RuntimeOwner) -> bool) -> usize {
        let owners: Vec<RuntimeOwner> = self
            .lanes()
            .filter_map(|lane| lane.scheduler.active().map(|active| active.tree))
            .filter(|owner| matches(owner))
            .collect();
        let mut stopped = 0;
        for owner in owners {
            if matches!(self.stop_owner_background_terminals(&owner), Ok(true)) {
                stopped += 1;
            }
        }
        stopped
    }

    pub(crate) fn idle_terminals(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<Vec<BackgroundTerminal>, TerminalsError> {
        let host = match self.host_for(owner) {
            Ok(host) => host,
            Err(RuntimeSlotError::Recovery) => return Err(TerminalsError::RecoveryRequired),
            Err(_) => return Ok(Vec::new()),
        };
        if matches!(host.state(), Ok(sage_acp_runtime::HostState::Recovery)) {
            return Err(TerminalsError::RecoveryRequired);
        }
        match host.native_rpc(NativeRpcIntent {
            owner: owner.clone(),
            request: NativeRpcRequest::BackgroundTerminals(TerminalAction::List),
        }) {
            Ok(NativeRpcReply::BackgroundTerminals(terminals)) => Ok(terminals),
            Err(HostError::Intent)
                if matches!(host.state(), Ok(sage_acp_runtime::HostState::Recovery)) =>
            {
                Err(TerminalsError::RecoveryRequired)
            }
            Ok(NativeRpcReply::Rejected) | Err(HostError::Intent) => Err(TerminalsError::Rejected),
            Err(HostError::Unavailable | HostError::Closed) => Ok(Vec::new()),
            Ok(_) | Err(_) => Err(TerminalsError::RecoveryRequired),
        }
    }
}

pub fn absent_runtime(action: &TerminalAction) -> Result<Vec<BackgroundTerminal>, TerminalsError> {
    match action {
        TerminalAction::List => Ok(Vec::new()),
        TerminalAction::Stop(_) | TerminalAction::StopAll => Err(TerminalsError::Stale),
    }
}

fn terminals_reply(
    list: bool,
    result: Result<NativeRpcReply, HostError>,
) -> Result<Vec<BackgroundTerminal>, TerminalsError> {
    match result {
        Ok(NativeRpcReply::BackgroundTerminals(terminals)) => Ok(terminals),
        Ok(NativeRpcReply::TerminalsStopped) => Ok(Vec::new()),
        Ok(NativeRpcReply::Rejected) | Err(HostError::State | HostError::Intent) => {
            Err(TerminalsError::Rejected)
        }
        Err(HostError::Deadline) if list => Err(TerminalsError::Rejected),
        Ok(_) | Err(_) => Err(TerminalsError::RecoveryRequired),
    }
}
