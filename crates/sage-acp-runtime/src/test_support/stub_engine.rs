use std::time::Instant;

use sage_acp_protocol::{
    contract::{SageServerRequestId, SageTurnId},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
};
use sage_acp_store::store::AdapterTurnCursor;

use crate::{
    ConfigCompletionSink, HostCancelIntent, HostCloseIntent, HostError, HostPromptIntent,
    HostSteerIntent, NativeRpcCompletionSink, PromptWrite, RuntimeEngine, SteerCompletionSink,
};

pub trait StubRuntimeEngine: Send + 'static {
    fn begin_native_rpc(
        &mut self,
        _intent: &sage_acp_core::goal::NativeRpcIntent,
        _deadline: Instant,
        completion: NativeRpcCompletionSink,
    ) -> Result<(), HostError> {
        completion.complete(Err(HostError::State));
        Ok(())
    }
    fn begin_configure_session(
        &mut self,
        _intent: &sage_acp_protocol::session_config::ConfigIntent,
        _deadline: Instant,
        completion: ConfigCompletionSink,
    ) -> Result<(), HostError> {
        completion.complete(Err(HostError::State));
        Ok(())
    }
    fn abandon_configuration(&mut self, _deadline: Instant) {}
    fn resolve_permission(
        &mut self,
        _owner: &RuntimeOwner,
        _request_id: &SageServerRequestId,
        _decision: PermissionDecision,
    ) -> Result<(), HostError> {
        Err(HostError::State)
    }
    fn activate(&mut self, _owner: &RuntimeOwner) -> Result<(), HostError> {
        Ok(())
    }
    fn prepare_prompt(&mut self, _intent: &HostPromptIntent) -> Result<SageTurnId, HostError> {
        Err(HostError::State)
    }
    fn dispatch_prompt(
        &mut self,
        _owner: &RuntimeOwner,
        _turn_id: &SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        Err(HostError::State)
    }
    fn dispatch_steer(&mut self, _intent: &HostSteerIntent) -> Result<(), HostError> {
        Err(HostError::State)
    }
    fn begin_steer(
        &mut self,
        intent: &HostSteerIntent,
        _deadline: Instant,
        completion: SteerCompletionSink,
    ) -> Result<(), HostError> {
        completion.complete(self.dispatch_steer(intent));
        Ok(())
    }
    fn retry_prompt(
        &mut self,
        _owner: &RuntimeOwner,
        _turn_id: &SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        Err(HostError::State)
    }
    fn record_delivery_unknown(
        &mut self,
        _owner: &RuntimeOwner,
        _turn_id: &SageTurnId,
    ) -> Result<(), HostError> {
        Ok(())
    }
    fn record_retry_exhausted(
        &mut self,
        _owner: &RuntimeOwner,
        _turn_id: &SageTurnId,
    ) -> Result<(), HostError> {
        Ok(())
    }
    fn begin_cancel(&mut self, _intent: &HostCancelIntent) -> Result<(), HostError> {
        Ok(())
    }
    fn dispatch_cancel(&mut self, _intent: &HostCancelIntent) -> Result<(), HostError> {
        Ok(())
    }
    fn accept_terminal(&mut self, _cursor: &AdapterTurnCursor) -> Result<(), HostError> {
        Ok(())
    }
    fn accept_latest_completed(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    fn begin_close(&mut self, _intent: &HostCloseIntent) -> Result<(), HostError> {
        Ok(())
    }
    fn converge_zero(&mut self, _intent: &HostCloseIntent) -> Result<(), HostError> {
        Ok(())
    }
    fn finalize_close(&mut self, _intent: &HostCloseIntent) -> Result<(), HostError> {
        Ok(())
    }
    fn begin_park(&mut self) -> Result<(), HostError> {
        Ok(())
    }
    fn park_zero(&mut self, _deadline: Instant) -> Result<(), HostError> {
        Ok(())
    }
    fn shutdown(&mut self, _deadline: Instant) -> Result<(), HostError> {
        Ok(())
    }
}

pub struct StubEngine<T>(pub T);

impl<T: StubRuntimeEngine> RuntimeEngine for StubEngine<T> {
    fn begin_native_rpc(
        &mut self,
        intent: &sage_acp_core::goal::NativeRpcIntent,
        deadline: Instant,
        completion: NativeRpcCompletionSink,
    ) -> Result<(), HostError> {
        self.0.begin_native_rpc(intent, deadline, completion)
    }
    fn begin_configure_session(
        &mut self,
        intent: &sage_acp_protocol::session_config::ConfigIntent,
        deadline: Instant,
        completion: ConfigCompletionSink,
    ) -> Result<(), HostError> {
        self.0.begin_configure_session(intent, deadline, completion)
    }
    fn abandon_configuration(&mut self, deadline: Instant) {
        self.0.abandon_configuration(deadline)
    }
    fn resolve_permission(
        &mut self,
        owner: &RuntimeOwner,
        request_id: &SageServerRequestId,
        decision: PermissionDecision,
    ) -> Result<(), HostError> {
        self.0.resolve_permission(owner, request_id, decision)
    }
    fn activate(&mut self, owner: &RuntimeOwner) -> Result<(), HostError> {
        self.0.activate(owner)
    }
    fn prepare_prompt(&mut self, intent: &HostPromptIntent) -> Result<SageTurnId, HostError> {
        self.0.prepare_prompt(intent)
    }
    fn dispatch_prompt(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        self.0.dispatch_prompt(owner, turn_id)
    }
    fn dispatch_steer(&mut self, intent: &HostSteerIntent) -> Result<(), HostError> {
        self.0.dispatch_steer(intent)
    }
    fn begin_steer(
        &mut self,
        intent: &HostSteerIntent,
        deadline: Instant,
        completion: SteerCompletionSink,
    ) -> Result<(), HostError> {
        self.0.begin_steer(intent, deadline, completion)
    }
    fn retry_prompt(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        self.0.retry_prompt(owner, turn_id)
    }
    fn record_delivery_unknown(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Result<(), HostError> {
        self.0.record_delivery_unknown(owner, turn_id)
    }
    fn record_retry_exhausted(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Result<(), HostError> {
        self.0.record_retry_exhausted(owner, turn_id)
    }
    fn begin_cancel(&mut self, intent: &HostCancelIntent) -> Result<(), HostError> {
        self.0.begin_cancel(intent)
    }
    fn dispatch_cancel(&mut self, intent: &HostCancelIntent) -> Result<(), HostError> {
        self.0.dispatch_cancel(intent)
    }
    fn accept_terminal(&mut self, cursor: &AdapterTurnCursor) -> Result<(), HostError> {
        self.0.accept_terminal(cursor)
    }
    fn accept_latest_completed(&mut self) -> Result<(), HostError> {
        self.0.accept_latest_completed()
    }
    fn begin_close(&mut self, intent: &HostCloseIntent) -> Result<(), HostError> {
        self.0.begin_close(intent)
    }
    fn converge_zero(&mut self, intent: &HostCloseIntent) -> Result<(), HostError> {
        self.0.converge_zero(intent)
    }
    fn finalize_close(&mut self, intent: &HostCloseIntent) -> Result<(), HostError> {
        self.0.finalize_close(intent)
    }
    fn begin_park(&mut self) -> Result<(), HostError> {
        self.0.begin_park()
    }
    fn park_zero(&mut self, deadline: Instant) -> Result<(), HostError> {
        self.0.park_zero(deadline)
    }
    fn shutdown(&mut self, deadline: Instant) -> Result<(), HostError> {
        self.0.shutdown(deadline)
    }
}
