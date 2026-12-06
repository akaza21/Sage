use super::*;

impl crate::runtime::RuntimeEngine for TestRuntime {
    fn activate(&mut self, _: &RuntimeOwner) -> Result<(), crate::runtime::HostError> {
        Ok(())
    }

    fn begin_native_rpc(
        &mut self,
        intent: &sage_acp_core::goal::NativeRpcIntent,
        _: Instant,
        completion: crate::runtime::NativeRpcCompletionSink,
    ) -> Result<(), crate::runtime::HostError> {
        if let (
            Some(terminals),
            sage_acp_core::goal::NativeRpcRequest::BackgroundTerminals(
                sage_acp_core::background_terminals::TerminalAction::List,
            ),
        ) = (&self.terminals, &intent.request)
        {
            let listed = terminals.lock().unwrap().clone();
            completion.complete(listed);
            return Ok(());
        }
        match &self.pending_native {
            Some(pending) => *pending.lock().unwrap() = Some(completion),
            None => completion.complete(Err(crate::runtime::HostError::State)),
        }
        Ok(())
    }

    fn begin_steer(
        &mut self,
        _: &crate::runtime::HostSteerIntent,
        _: Instant,
        completion: crate::runtime::SteerCompletionSink,
    ) -> Result<(), crate::runtime::HostError> {
        let Some(attempts) = &self.steer_attempts else {
            return Err(crate::runtime::HostError::State);
        };
        if attempts.fetch_add(1, Ordering::SeqCst) == 0 {
            *self.pending_steer.as_ref().unwrap().lock().unwrap() = Some(completion);
        } else {
            completion.complete(Ok(()));
        }
        Ok(())
    }

    fn prepare_prompt(
        &mut self,
        _: &crate::runtime::HostPromptIntent,
    ) -> Result<sage_acp_protocol::contract::SageTurnId, crate::runtime::HostError> {
        if let Some(recovery) = &self.blocking_prepare {
            recovery
                .entered
                .send(())
                .map_err(|_| crate::runtime::HostError::RecoveryRequired)?;
            recovery
                .release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(1))
                .map_err(|_| crate::runtime::HostError::RecoveryRequired)?;
            return sage_acp_protocol::contract::SageTurnId::parse("turn-timeout-recovery")
                .map_err(|_| crate::runtime::HostError::Intent);
        }
        let Some((failure, trace)) = &self.script else {
            return Err(crate::runtime::HostError::Unavailable);
        };
        trace.lock().unwrap().send += 1;
        if matches!(failure, OperationFailure::Send) {
            return Err(crate::runtime::HostError::RecoveryRequired);
        }
        sage_acp_protocol::contract::SageTurnId::parse("turn-operation-recovery")
            .map_err(|_| crate::runtime::HostError::Intent)
    }

    fn dispatch_prompt(
        &mut self,
        _: &RuntimeOwner,
        turn: &sage_acp_protocol::contract::SageTurnId,
    ) -> Result<crate::runtime::PromptWrite, crate::runtime::HostError> {
        if matches!(self.script, Some((OperationFailure::SignIn, _))) {
            return Err(crate::runtime::HostError::SignInRequired);
        }
        self.script
            .as_ref()
            .map(|_| crate::runtime::PromptWrite::Complete(turn.clone()))
            .ok_or(crate::runtime::HostError::Unavailable)
    }

    fn retry_prompt(
        &mut self,
        _: &RuntimeOwner,
        _: &sage_acp_protocol::contract::SageTurnId,
    ) -> Result<crate::runtime::PromptWrite, crate::runtime::HostError> {
        Err(crate::runtime::HostError::Unavailable)
    }

    fn record_delivery_unknown(
        &mut self,
        _: &RuntimeOwner,
        _: &sage_acp_protocol::contract::SageTurnId,
    ) -> Result<(), crate::runtime::HostError> {
        Ok(())
    }

    fn record_retry_exhausted(
        &mut self,
        _: &RuntimeOwner,
        _: &sage_acp_protocol::contract::SageTurnId,
    ) -> Result<(), crate::runtime::HostError> {
        Ok(())
    }

    fn begin_cancel(
        &mut self,
        _: &crate::runtime::HostCancelIntent,
    ) -> Result<(), crate::runtime::HostError> {
        let Some((failure, trace)) = &self.script else {
            return Ok(());
        };
        trace.lock().unwrap().cancel += 1;
        if matches!(failure, OperationFailure::Cancel) {
            Err(crate::runtime::HostError::RecoveryRequired)
        } else {
            Ok(())
        }
    }

    fn dispatch_cancel(
        &mut self,
        _: &crate::runtime::HostCancelIntent,
    ) -> Result<(), crate::runtime::HostError> {
        Ok(())
    }

    fn accept_terminal(
        &mut self,
        _: &sage_acp_store::store::AdapterTurnCursor,
    ) -> Result<(), crate::runtime::HostError> {
        Ok(())
    }

    fn begin_close(
        &mut self,
        _: &crate::runtime::HostCloseIntent,
    ) -> Result<(), crate::runtime::HostError> {
        if let Some(recovery) = self.blocking_close.as_mut() {
            recovery.attempts += 1;
            return (recovery.attempts > 1)
                .then_some(())
                .ok_or(crate::runtime::HostError::RecoveryRequired);
        }
        let Some((failure, trace)) = &self.script else {
            return Ok(());
        };
        let mut trace = trace.lock().unwrap();
        trace.close += 1;
        if matches!(failure, OperationFailure::CloseEffect) {
            if trace.close == 1 {
                Err(crate::runtime::HostError::RecoveryRequired)
            } else {
                Err(crate::runtime::HostError::Intent)
            }
        } else {
            Ok(())
        }
    }

    fn converge_zero(
        &mut self,
        _: &crate::runtime::HostCloseIntent,
    ) -> Result<(), crate::runtime::HostError> {
        if let Some(recovery) = &self.blocking_close {
            recovery
                .entered
                .send(())
                .map_err(|_| crate::runtime::HostError::RecoveryRequired)?;
            recovery
                .release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(1))
                .map_err(|_| crate::runtime::HostError::RecoveryRequired)?;
        }
        Ok(())
    }

    fn finalize_close(
        &mut self,
        _: &crate::runtime::HostCloseIntent,
    ) -> Result<(), crate::runtime::HostError> {
        Ok(())
    }

    fn shutdown(&mut self, _: Instant) -> Result<(), crate::runtime::HostError> {
        let Some((failure, trace)) = &self.script else {
            return Ok(());
        };
        let mut trace = trace.lock().unwrap();
        trace.shutdown += 1;
        if matches!(failure, OperationFailure::Shutdown) && trace.shutdown == 1 {
            Err(crate::runtime::HostError::RecoveryRequired)
        } else {
            Ok(())
        }
    }
}
