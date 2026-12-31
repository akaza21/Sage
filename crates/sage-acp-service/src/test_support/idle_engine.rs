use sage_acp_core::{BackgroundTerminal, NativeRpcReply};
use sage_acp_protocol::{
    contract::SageTurnId,
    scheduler::{RuntimeOwner, TreeLease},
};
use sage_acp_runtime::*;
use sage_acp_store::{AdapterTurnCursor, SendObservation};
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
    pub terminals_recovery_required: bool,
    pub fail_shutdown: bool,
    pub stop_all_calls: Option<Arc<std::sync::atomic::AtomicUsize>>,
    pub shutdown_calls: Option<Arc<std::sync::atomic::AtomicUsize>>,
    pub tree: Option<TreeLease>,
}

impl RuntimeEngine for IdleEngine {
    fn activate(&mut self, _: &RuntimeOwner) -> Result<(), HostError> {
        Ok(())
    }
    fn begin_native_rpc(
        &mut self,
        intent: &sage_acp_core::NativeRpcIntent,
        _: Instant,
        completion: NativeRpcCompletionSink,
    ) -> Result<(), HostError> {
        if matches!(
            intent.request,
            sage_acp_core::NativeRpcRequest::BackgroundTerminals(
                sage_acp_core::TerminalAction::StopAll
            )
        ) {
            if let Some(counter) = &self.stop_all_calls {
                counter.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            }
            self.runs_command = false;
            completion.complete(Ok(NativeRpcReply::TerminalsStopped));
            return Ok(());
        }
        match &self.answering {
            Some(pending) => {
                *pending.lock().unwrap() = Some(completion);
            }
            None if self.terminals_recovery_required => {
                completion.complete(Err(HostError::RecoveryRequired));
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
        _: &SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        self.process_gone
            .then_some(PromptWrite::ZeroBytes)
            .ok_or(HostError::RecoveryRequired)
    }
    fn observe_send(
        &mut self,
        _: &RuntimeOwner,
        _: &SageTurnId,
        _: SendObservation,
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
        if let Some(counter) = &self.shutdown_calls {
            counter.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
        if self.fail_shutdown {
            return Err(HostError::RecoveryRequired);
        }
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
