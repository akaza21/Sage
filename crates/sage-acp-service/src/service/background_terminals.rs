use super::*;
use sage_acp_core::{
    background_terminals::{BackgroundTerminal, TerminalAction},
    goal::{NativeRpcIntent, NativeRpcReply, NativeRpcRequest},
};
use sage_acp_protocol::scheduler::RuntimeOwner;
use sage_acp_runtime::HostError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalsError {
    Stale,
    Rejected,
    RecoveryRequired,
}

impl AcpService {
    pub fn background_terminals(
        &self,
        owner: RuntimeOwner,
        action: TerminalAction,
    ) -> Result<Vec<BackgroundTerminal>, TerminalsError> {
        let list = action == TerminalAction::List;
        let Some(host) = self
            .lane_for(&owner)
            .and_then(|lane| lane.runtime.for_owner(&owner).ok())
        else {
            return absent_runtime(&action);
        };
        let result = host.native_rpc(NativeRpcIntent {
            owner: owner.clone(),
            request: NativeRpcRequest::BackgroundTerminals(action),
        });
        if matches!(
            result,
            Err(HostError::Unavailable
                | HostError::Closed
                | HostError::DeliveryUnknown
                | HostError::RecoveryRequired)
        ) {
            self.retain_config_effect_recovery(owner, host);
        }
        terminals_reply(list, result)
    }

    pub(crate) fn idle_terminals(
        &self,
        owner: &RuntimeOwner,
    ) -> Result<Vec<BackgroundTerminal>, TerminalsError> {
        let Some(host) = self
            .lane_for(owner)
            .and_then(|lane| lane.runtime.for_owner(owner).ok())
        else {
            return Ok(Vec::new());
        };
        match host.native_rpc(NativeRpcIntent {
            owner: owner.clone(),
            request: NativeRpcRequest::BackgroundTerminals(TerminalAction::List),
        }) {
            Ok(NativeRpcReply::BackgroundTerminals(terminals)) => Ok(terminals),
            Ok(NativeRpcReply::Rejected) | Err(HostError::Intent) => Err(TerminalsError::Rejected),
            Err(HostError::Unavailable | HostError::Closed | HostError::RecoveryRequired) => {
                Ok(Vec::new())
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_terminal_replies_answer_and_a_refused_request_never_reads_as_done() {
        let terminal = BackgroundTerminal {
            handle: "7".into(),
            command: "npm run dev".into(),
            cwd: None,
        };
        assert_eq!(
            terminals_reply(
                true,
                Ok(NativeRpcReply::BackgroundTerminals(vec![terminal.clone()]))
            ),
            Ok(vec![terminal])
        );
        assert_eq!(
            terminals_reply(false, Ok(NativeRpcReply::TerminalsStopped)),
            Ok(Vec::new())
        );
        for (list, refused) in [
            (true, Err(HostError::Intent)),
            (true, Ok(NativeRpcReply::Rejected)),
            (false, Err(HostError::State)),
            (false, Err(HostError::Intent)),
            (true, Err(HostError::Deadline)),
        ] {
            assert_eq!(
                terminals_reply(list, refused),
                Err(TerminalsError::Rejected)
            );
        }
        for unknown in [
            Ok(NativeRpcReply::UsageRead),
            Err(HostError::DeliveryUnknown),
            Err(HostError::Closed),
            Err(HostError::Deadline),
        ] {
            assert_eq!(
                terminals_reply(false, unknown),
                Err(TerminalsError::RecoveryRequired)
            );
        }
    }
}
