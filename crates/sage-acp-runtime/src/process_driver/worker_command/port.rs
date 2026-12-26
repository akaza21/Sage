use std::{sync::mpsc::RecvTimeoutError, time::Instant};

use crate::{
    ConfigCompletionSink, HostCancelIntent, HostCloseIntent, HostError, HostPromptIntent,
    HostSteerIntent, NativeRpcCompletionSink, PromptWrite, RuntimeEngine, SteerCompletionSink,
    prompt_diagnostics::failed,
};
use sage_acp_protocol::{
    contract::{SageServerRequestId, SageTurnId},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
};
use sage_acp_store::{AdapterTurnCursor, SendObservation};

use super::{ProcessLivePort, WorkerCommand, WorkerReply, map_mailbox};

impl RuntimeEngine for ProcessLivePort {
    fn begin_native_rpc(
        &mut self,
        intent: &sage_acp_core::NativeRpcIntent,
        deadline: Instant,
        completion: NativeRpcCompletionSink,
    ) -> Result<(), HostError> {
        self.ensure_open(&intent.owner)?;
        let intent = intent.clone();
        self.begin(WorkerCommand::NativeRpc { intent, completion }, deadline)
    }

    fn begin_configure_session(
        &mut self,
        intent: &sage_acp_protocol::session_config::ConfigIntent,
        deadline: Instant,
        completion: ConfigCompletionSink,
    ) -> Result<(), HostError> {
        self.ensure_open(&intent.owner)?;
        let intent = intent.clone();
        self.begin(
            WorkerCommand::ConfigureSession { intent, completion },
            deadline,
        )
    }

    fn abandon_configuration(&mut self, deadline: Instant) {
        let owner = self.owner.clone();
        let command = WorkerCommand::AbandonConfiguration { owner };
        if deadline > Instant::now() {
            if let Ok(response) = self.mailbox.submit_worker_until(command, deadline) {
                let _ = response.recv_timeout(deadline.saturating_duration_since(Instant::now()));
            }
        } else {
            let _ = self.mailbox.submit_worker(command);
        }
    }

    fn resolve_permission(
        &mut self,
        owner: &RuntimeOwner,
        request_id: &SageServerRequestId,
        decision: PermissionDecision,
    ) -> Result<(), HostError> {
        self.ensure_open(owner)?;
        self.tell(WorkerCommand::ResolvePermission {
            owner: owner.clone(),
            request_id: request_id.clone(),
            decision,
        })
    }

    fn activate(&mut self, owner: &RuntimeOwner) -> Result<(), HostError> {
        self.ensure_owner(owner)
    }

    fn prepare_prompt(&mut self, intent: &HostPromptIntent) -> Result<SageTurnId, HostError> {
        match self.call(WorkerCommand::PreparePrompt(intent.clone()))? {
            WorkerReply::Prepared(turn_id) => Ok(turn_id),
            _ => Err(HostError::State),
        }
    }

    fn dispatch_prompt(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
    ) -> Result<PromptWrite, HostError> {
        let started = Instant::now();
        let log =
            |stage| move |error: &HostError| failed(stage, started, error, owner.runtime_epoch);
        let command = WorkerCommand::DispatchPrompt {
            owner: owner.clone(),
            turn_id: turn_id.clone(),
        };
        let reply = self.call(command).inspect_err(log("engine.write"))?;
        let WorkerReply::Write(write) = reply else {
            return Err(HostError::State).inspect_err(log("engine.write"));
        };
        match write {
            PromptWrite::Complete => self
                .observe_send(owner, turn_id, SendObservation::CompleteBytes)
                .inspect_err(log("engine.observe_complete"))?,
            PromptWrite::ZeroBytes => self
                .observe_send(owner, turn_id, SendObservation::ZeroBytes)
                .inspect_err(log("engine.observe_zero"))?,
            PromptWrite::PossibleBytes => {}
        }
        Ok(write)
    }

    fn observe_send(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        observation: SendObservation,
    ) -> Result<(), HostError> {
        self.tell(WorkerCommand::ObserveSend {
            owner: owner.clone(),
            turn_id: turn_id.clone(),
            observation,
        })
    }

    fn begin_steer(
        &mut self,
        intent: &HostSteerIntent,
        deadline: Instant,
        completion: SteerCompletionSink,
    ) -> Result<(), HostError> {
        self.ensure_open(&intent.owner)?;
        let intent = intent.clone();
        self.mailbox
            .submit_worker_until(WorkerCommand::Steer { intent, completion }, deadline)
            .map_err(map_mailbox)?;
        Ok(())
    }

    fn begin_cancel(&mut self, intent: &HostCancelIntent) -> Result<(), HostError> {
        self.tell(WorkerCommand::BeginCancel(intent.clone()))
    }

    fn dispatch_cancel(&mut self, intent: &HostCancelIntent) -> Result<(), HostError> {
        self.tell(WorkerCommand::DispatchCancel(intent.clone()))
    }

    fn accept_terminal(&mut self, cursor: &AdapterTurnCursor) -> Result<(), HostError> {
        self.tell(WorkerCommand::AcceptTerminal {
            owner: self.owner.clone(),
            cursor: cursor.clone(),
        })
    }

    fn accept_latest_completed(&mut self) -> Result<(), HostError> {
        self.tell(WorkerCommand::AcceptLatestCompleted)
    }

    fn begin_close(&mut self, intent: &HostCloseIntent) -> Result<(), HostError> {
        self.ensure_open(&intent.command.owner)?;
        self.tell(WorkerCommand::BeginClose(intent.command.clone()))
    }

    fn converge_zero(&mut self, intent: &HostCloseIntent) -> Result<(), HostError> {
        self.ensure_owner(&intent.command.owner)?;
        if self.zero_proof.is_none() {
            let owner = self.owner.clone();
            let WorkerReply::Zero(proof) = self.call(WorkerCommand::WaitZero { owner })? else {
                return Err(HostError::State);
            };
            self.zero_proof = Some(proof);
        }
        Ok(())
    }

    fn finalize_close(&mut self, intent: &HostCloseIntent) -> Result<(), HostError> {
        let proof = self.zero_proof.clone();
        self.tell(WorkerCommand::FinalizeClose {
            command: intent.command.clone(),
            proof: proof.ok_or(HostError::RecoveryRequired)?,
        })?;
        self.zero_proof = None;
        Ok(())
    }

    fn begin_park(&mut self) -> Result<(), HostError> {
        unless_ended(self.tell(WorkerCommand::BeginPark))
    }

    fn park_zero(&mut self, deadline: Instant) -> Result<(), HostError> {
        let owner = self.owner.clone();
        match self.call_until(WorkerCommand::WaitZero { owner }, deadline) {
            Ok(WorkerReply::Zero(_)) => {}
            reply => return unless_ended(reply.and(Err(HostError::State))),
        }
        #[cfg(any(test, feature = "test-support"))]
        if std::mem::take(&mut self.finish_park_failure) {
            return Err(HostError::Deadline);
        }
        let owner = self.owner.clone();
        let parked = self.call_until(WorkerCommand::ParkAfterZero { owner }, deadline);
        unless_ended(parked.and_then(WorkerReply::unit))
    }

    fn shutdown(&mut self, deadline: Instant) -> Result<(), HostError> {
        let stopped = self.call_until(WorkerCommand::Shutdown, deadline);
        match (stopped.and_then(WorkerReply::unit), &self.managed_runner) {
            (Ok(()) | Err(HostError::Closed | HostError::Deadline), Some(runner)) => {
                runner.join_before(deadline)
            }
            (Ok(()) | Err(HostError::Closed), None) => Ok(()),
            (Err(error), _) => Err(error),
        }
    }
}

/// A worker that already ended has nothing left to park.
fn unless_ended(result: Result<(), HostError>) -> Result<(), HostError> {
    match result {
        Err(HostError::Closed | HostError::State) => Ok(()),
        result => result,
    }
}

impl ProcessLivePort {
    fn ensure_owner(&self, owner: &RuntimeOwner) -> Result<(), HostError> {
        (&self.owner == owner)
            .then_some(())
            .ok_or(HostError::Intent)
    }

    fn ensure_open(&self, owner: &RuntimeOwner) -> Result<(), HostError> {
        self.ensure_owner(owner)?;
        self.zero_proof
            .is_none()
            .then_some(())
            .ok_or(HostError::Intent)
    }

    fn tell(&self, command: WorkerCommand) -> Result<(), HostError> {
        self.call(command)?.unit()
    }

    fn begin(&self, command: WorkerCommand, deadline: Instant) -> Result<(), HostError> {
        self.mailbox
            .submit_worker_until(command, deadline)
            .map_err(map_mailbox)?
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => HostError::Deadline,
                RecvTimeoutError::Disconnected => HostError::Closed,
            })??
            .unit()
    }
}
