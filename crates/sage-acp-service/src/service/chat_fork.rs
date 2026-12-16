use sage_acp_core::{NativeRpcIntent, NativeRpcReply, NativeRpcRequest};
use sage_acp_protocol::{intent::ExternalId, scheduler::RuntimeOwner};
use sage_acp_runtime::HostError;
use sage_acp_store::ForkSource;

use super::AcpService;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChatForkError {
    #[error("This chat can't be forked until its harness is running and idle.")]
    Unavailable,
    #[error("The harness declined to fork this chat.")]
    Rejected,
    #[error("This chat is too long to fork.")]
    TooLarge,
    #[error("The harness did not confirm the fork; try again.")]
    RecoveryRequired,
    #[error(
        "This chat's harness still holds too many earlier forks. Try again once its current turn ends or the chat restarts."
    )]
    TooManyForks,
}

impl AcpService {
    pub fn fork_native_session(&self, source: &ForkSource) -> Result<ExternalId, ChatForkError> {
        let owner = RuntimeOwner {
            project_id: source.project_id.clone(),
            chat_id: source.chat_id.clone(),
            session_id: source.session_id.clone(),
            runtime_epoch: source.runtime_epoch,
        };
        let host = self
            .host_for(&owner)
            .map_err(|_| ChatForkError::Unavailable)?;
        let result = host.native_rpc(NativeRpcIntent {
            owner: owner.clone(),
            request: match &source.target {
                Some(target) => NativeRpcRequest::Control(
                    sage_acp_protocol::session_control::SessionControl::ForkAt {
                        target: target.clone(),
                    },
                ),
                None => NativeRpcRequest::ForkSession,
            },
        });
        if matches!(
            result,
            Err(HostError::Unavailable
                | HostError::Closed
                | HostError::Deadline
                | HostError::DeliveryUnknown
                | HostError::RecoveryRequired)
        ) {
            self.retain_config_effect_recovery(owner, host);
        }
        fork_reply(result)
    }

    pub fn load_fork_history(
        &self,
        project_id: sage_acp_protocol::contract::SageProjectId,
        parent_chat_id: sage_acp_protocol::contract::SageChatId,
        child_chat_id: sage_acp_protocol::contract::SageChatId,
        cursor: Option<sage_acp_store::TurnPageCursor>,
    ) -> Result<sage_acp_store::AcpChatPage, sage_acp_store::StoreError> {
        sage_acp_store::load_fork_history(
            &self.database,
            project_id,
            parent_chat_id,
            child_chat_id,
            cursor,
        )
    }

    pub fn release_native_fork(
        &self,
        source: &ForkSource,
        fork: &ExternalId,
        committed: bool,
    ) -> bool {
        let owner = RuntimeOwner {
            project_id: source.project_id.clone(),
            chat_id: source.chat_id.clone(),
            session_id: source.session_id.clone(),
            runtime_epoch: source.runtime_epoch,
        };
        let Ok(host) = self.host_for(&owner) else {
            return false;
        };
        let result = host.native_rpc(NativeRpcIntent {
            owner: owner.clone(),
            request: NativeRpcRequest::ReleaseFork {
                fork: fork.clone(),
                committed,
            },
        });
        if matches!(
            result,
            Err(HostError::DeliveryUnknown | HostError::RecoveryRequired)
        ) {
            self.retain_config_effect_recovery(owner, host);
        }
        matches!(result, Ok(NativeRpcReply::Released))
    }
}

fn fork_reply(result: Result<NativeRpcReply, HostError>) -> Result<ExternalId, ChatForkError> {
    match result {
        Ok(NativeRpcReply::Forked(external)) => Ok(external),
        Ok(NativeRpcReply::TooLarge) => Err(ChatForkError::TooLarge),
        Ok(NativeRpcReply::Rejected) => Err(ChatForkError::Rejected),
        Ok(
            NativeRpcReply::GoalApplied
            | NativeRpcReply::GoalCommand(_)
            | NativeRpcReply::TurnsPage(_)
            | NativeRpcReply::SessionsPage(_)
            | NativeRpcReply::Released
            | NativeRpcReply::UsageRead
            | NativeRpcReply::BackgroundTerminals(_)
            | NativeRpcReply::TerminalsStopped
            | NativeRpcReply::Controlled(_)
            | NativeRpcReply::ControlRefused(_)
            | NativeRpcReply::FileRewindPlan(_)
            | NativeRpcReply::McpServers(_)
            | NativeRpcReply::McpSignIn(_),
        ) => Err(ChatForkError::RecoveryRequired),
        Err(HostError::Intent | HostError::State) => Err(ChatForkError::Unavailable),
        Err(HostError::Capacity) => Err(ChatForkError::TooManyForks),
        Err(_) => Err(ChatForkError::RecoveryRequired),
    }
}
