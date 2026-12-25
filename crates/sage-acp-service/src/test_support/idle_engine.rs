use sage_acp_core::{BackgroundTerminal, NativeRpcReply};
use sage_acp_protocol::{
    contract::SageTurnId,
    scheduler::{RuntimeOwner, TreeLease},
};
use sage_acp_runtime::*;
use sage_acp_store::AdapterTurnCursor;
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

#[derive(Default)]
pub struct IdleEngine {
    pub answering: Option<Arc<Mutex<Option<NativeRpcCompletionSink>>>>,
    pub prepares: Option<SageTurnId>,
    pub process_gone: bool,
    pub runs_command: bool,
    pub tree: Option<TreeLease>,
}

impl RuntimeEngine for IdleEngine {
    fn activate(&mut self, _: &RuntimeOwner) -> Result<(), HostError> {
        Ok(())
    }
    fn begin_native_rpc(
        &mut self,
        _: &sage_acp_core::NativeRpcIntent,
        _: Instant,
        completion: NativeRpcCompletionSink,
    ) -> Result<(), HostError> {
        match &self.answering {
            Some(pending) => {
                *pending.lock().unwrap() = Some(completion);
            }
            None if self.runs_command => {
                completion.complete(Ok(NativeRpcReply::BackgroundTerminals(vec![
                    BackgroundTerminal {
                        handle: "dev".into(),
                        command: "npm run dev".into(),
                        cwd: None,
                    },
                ])));
            }
            None => completion.complete(Err(HostError::State)),
        }
        Ok(())
    }
    fn prepare_prompt(&mut self, _: &HostPromptIntent) -> Result<SageTurnId, HostError> {
        let turn = self.prepares.take().ok_or(HostError::State)?;
        if let Some(read) = self
            .answering
            .as_ref()
            .and_then(|pending| pending.lock().unwrap().take())
        {
            read.complete(Err(HostError::RecoveryRequired));
        }
        Ok(turn)
    }
    fn dispatch_prompt(
        &mut self,
        _: &RuntimeOwner,
        turn: &SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        self.process_gone
            .then(|| PromptWrite::ZeroBytes(turn.clone()))
            .ok_or(HostError::RecoveryRequired)
    }
    fn retry_prompt(
        &mut self,
        owner: &RuntimeOwner,
        turn: &SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        self.dispatch_prompt(owner, turn)
    }
    fn record_delivery_unknown(
        &mut self,
        _: &RuntimeOwner,
        _: &SageTurnId,
    ) -> Result<(), HostError> {
        Err(HostError::State)
    }
    fn record_retry_exhausted(
        &mut self,
        _: &RuntimeOwner,
        _: &SageTurnId,
    ) -> Result<(), HostError> {
        Ok(())
    }
    fn begin_cancel(&mut self, _: &HostCancelIntent) -> Result<(), HostError> {
        Err(HostError::State)
    }
    fn dispatch_cancel(&mut self, _: &HostCancelIntent) -> Result<(), HostError> {
        Err(HostError::State)
    }
    fn accept_terminal(&mut self, _: &AdapterTurnCursor) -> Result<(), HostError> {
        Ok(())
    }
    fn begin_close(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        Ok(())
    }
    fn converge_zero(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        Ok(())
    }
    fn finalize_close(&mut self, _: &HostCloseIntent) -> Result<(), HostError> {
        Ok(())
    }
    fn shutdown(&mut self, _: Instant) -> Result<(), HostError> {
        if let Some(tree) = self.tree.take() {
            let _ = tree.zero_process_converged();
        }
        Ok(())
    }
}

pub struct Shutdown;

impl RuntimeShutdownRecovery for Shutdown {
    fn shutdown_recovery_before(
        &self,
        _: Instant,
    ) -> Result<sage_acp_core::ZeroProcessToken, HostError> {
        Ok(sage_acp_core::ZeroProcessToken::for_test(1))
    }
}
