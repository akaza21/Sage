use super::*;

impl sage_acp_runtime::RuntimeEngine for TestRuntime {
    fn activate(&mut self, _: &RuntimeOwner) -> Result<(), sage_acp_runtime::HostError> {
        Ok(())
    }

    fn begin_native_rpc(
        &mut self,
        intent: &sage_acp_core::goal::NativeRpcIntent,
        _: Instant,
        completion: sage_acp_runtime::NativeRpcCompletionSink,
    ) -> Result<(), sage_acp_runtime::HostError> {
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
            None => completion.complete(Err(sage_acp_runtime::HostError::State)),
        }
        Ok(())
    }

    fn begin_steer(
        &mut self,
        _: &sage_acp_runtime::HostSteerIntent,
        _: Instant,
        completion: sage_acp_runtime::SteerCompletionSink,
    ) -> Result<(), sage_acp_runtime::HostError> {
        let Some(attempts) = &self.steer_attempts else {
            return Err(sage_acp_runtime::HostError::State);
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
        _: &sage_acp_runtime::HostPromptIntent,
    ) -> Result<sage_acp_protocol::contract::SageTurnId, sage_acp_runtime::HostError> {
        if let Some(recovery) = &self.blocking_prepare {
            recovery
                .entered
                .send(())
                .map_err(|_| sage_acp_runtime::HostError::RecoveryRequired)?;
            recovery
                .release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(1))
                .map_err(|_| sage_acp_runtime::HostError::RecoveryRequired)?;
            return sage_acp_protocol::contract::SageTurnId::parse("turn-timeout-recovery")
                .map_err(|_| sage_acp_runtime::HostError::Intent);
        }
        let Some((failure, trace)) = &self.script else {
            return Err(sage_acp_runtime::HostError::Unavailable);
        };
        trace.lock().unwrap().send += 1;
        if matches!(failure, OperationFailure::Send) {
            return Err(sage_acp_runtime::HostError::RecoveryRequired);
        }
        sage_acp_protocol::contract::SageTurnId::parse("turn-operation-recovery")
            .map_err(|_| sage_acp_runtime::HostError::Intent)
    }

    fn dispatch_prompt(
        &mut self,
        _: &RuntimeOwner,
        turn: &sage_acp_protocol::contract::SageTurnId,
    ) -> Result<sage_acp_runtime::PromptWrite, sage_acp_runtime::HostError> {
        if matches!(self.script, Some((OperationFailure::SignIn, _))) {
            return Err(sage_acp_runtime::HostError::SignInRequired);
        }
        self.script
            .as_ref()
            .map(|_| sage_acp_runtime::PromptWrite::Complete(turn.clone()))
            .ok_or(sage_acp_runtime::HostError::Unavailable)
    }

    fn retry_prompt(
        &mut self,
        _: &RuntimeOwner,
        _: &sage_acp_protocol::contract::SageTurnId,
    ) -> Result<sage_acp_runtime::PromptWrite, sage_acp_runtime::HostError> {
        Err(sage_acp_runtime::HostError::Unavailable)
    }

    fn record_delivery_unknown(
        &mut self,
        _: &RuntimeOwner,
        _: &sage_acp_protocol::contract::SageTurnId,
    ) -> Result<(), sage_acp_runtime::HostError> {
        Ok(())
    }

    fn record_retry_exhausted(
        &mut self,
        _: &RuntimeOwner,
        _: &sage_acp_protocol::contract::SageTurnId,
    ) -> Result<(), sage_acp_runtime::HostError> {
        Ok(())
    }

    fn begin_cancel(
        &mut self,
        _: &sage_acp_runtime::HostCancelIntent,
    ) -> Result<(), sage_acp_runtime::HostError> {
        let Some((failure, trace)) = &self.script else {
            return Ok(());
        };
        trace.lock().unwrap().cancel += 1;
        if matches!(failure, OperationFailure::Cancel) {
            Err(sage_acp_runtime::HostError::RecoveryRequired)
        } else {
            Ok(())
        }
    }

    fn dispatch_cancel(
        &mut self,
        _: &sage_acp_runtime::HostCancelIntent,
    ) -> Result<(), sage_acp_runtime::HostError> {
        Ok(())
    }

    fn accept_terminal(
        &mut self,
        _: &sage_acp_store::store::AdapterTurnCursor,
    ) -> Result<(), sage_acp_runtime::HostError> {
        Ok(())
    }

    fn begin_close(
        &mut self,
        _: &sage_acp_runtime::HostCloseIntent,
    ) -> Result<(), sage_acp_runtime::HostError> {
        if let Some(recovery) = self.blocking_close.as_mut() {
            recovery.attempts += 1;
            return (recovery.attempts > 1)
                .then_some(())
                .ok_or(sage_acp_runtime::HostError::RecoveryRequired);
        }
        let Some((failure, trace)) = &self.script else {
            return Ok(());
        };
        let mut trace = trace.lock().unwrap();
        trace.close += 1;
        if matches!(failure, OperationFailure::CloseEffect) {
            if trace.close == 1 {
                Err(sage_acp_runtime::HostError::RecoveryRequired)
            } else {
                Err(sage_acp_runtime::HostError::Intent)
            }
        } else {
            Ok(())
        }
    }

    fn converge_zero(
        &mut self,
        _: &sage_acp_runtime::HostCloseIntent,
    ) -> Result<(), sage_acp_runtime::HostError> {
        if let Some(recovery) = &self.blocking_close {
            recovery
                .entered
                .send(())
                .map_err(|_| sage_acp_runtime::HostError::RecoveryRequired)?;
            recovery
                .release
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(1))
                .map_err(|_| sage_acp_runtime::HostError::RecoveryRequired)?;
        }
        Ok(())
    }

    fn finalize_close(
        &mut self,
        _: &sage_acp_runtime::HostCloseIntent,
    ) -> Result<(), sage_acp_runtime::HostError> {
        Ok(())
    }

    fn shutdown(&mut self, _: Instant) -> Result<(), sage_acp_runtime::HostError> {
        let Some((failure, trace)) = &self.script else {
            return Ok(());
        };
        let mut trace = trace.lock().unwrap();
        trace.shutdown += 1;
        if matches!(failure, OperationFailure::Shutdown) && trace.shutdown == 1 {
            Err(sage_acp_runtime::HostError::RecoveryRequired)
        } else {
            Ok(())
        }
    }
}
