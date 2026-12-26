use sage_acp_core::{NativeRpcIntent, NativeRpcReply, NativeRpcRequest};
use sage_acp_protocol::{intent::ExternalId, session_control::SessionControl};
use sage_acp_runtime::HostError;
use sage_acp_store::ForkSource;

use super::AcpService;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ChatForkError {
    #[error("This chat can't be forked until its harness is running and idle.")]
    Unavailable,
    #[error("The harness declined to fork this chat.")]
    Rejected,
    #[error(
        "The agent can't fork from this earlier answer. You can still fork from the latest answer."
    )]
    EarlierAnswer,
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
        let host = self
            .host_for(&source.owner)
            .map_err(|_| ChatForkError::Unavailable)?;
        let request = match &source.target {
            Some(target) => NativeRpcRequest::Control(SessionControl::ForkAt {
                target: target.clone(),
            }),
            None => NativeRpcRequest::ForkSession,
        };
        match fork_reply(self.native_rpc(&source.owner, &host, request, false)) {
            Err(ChatForkError::Rejected) if source.target.is_some() => {
                Err(ChatForkError::EarlierAnswer)
            }
            reply => reply,
        }
    }

    pub fn release_native_fork(
        &self,
        source: &ForkSource,
        fork: &ExternalId,
        committed: bool,
    ) -> bool {
        let owner = source.owner.clone();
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
            self.retain_config_effect_recovery(&owner, &host);
        }
        matches!(result, Ok(NativeRpcReply::Released))
    }
}

fn fork_reply(result: Result<NativeRpcReply, HostError>) -> Result<ExternalId, ChatForkError> {
    match result {
        Ok(NativeRpcReply::Forked(external)) => Ok(external),
        Ok(NativeRpcReply::TooLarge) => Err(ChatForkError::TooLarge),
        Ok(NativeRpcReply::Rejected) => Err(ChatForkError::Rejected),
        Ok(_) => Err(ChatForkError::RecoveryRequired),
        Err(HostError::Intent | HostError::State) => Err(ChatForkError::Unavailable),
        Err(HostError::Capacity) => Err(ChatForkError::TooManyForks),
        Err(_) => Err(ChatForkError::RecoveryRequired),
    }
}
