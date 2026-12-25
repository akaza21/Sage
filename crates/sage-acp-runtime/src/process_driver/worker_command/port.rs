use std::{sync::mpsc::RecvTimeoutError, time::Instant};

use crate::{
    ConfigCompletionSink, HostCancelIntent, HostError, HostPromptIntent, HostSteerIntent,
    LiveRuntimePort, LiveWrite, NativeRpcCompletionSink, SteerCompletionSink,
};
use sage_acp_protocol::{
    contract::{SageServerRequestId, SageTurnId},
    permissions::PermissionDecision,
    scheduler::RuntimeOwner,
};
use sage_acp_store::{AdapterTurnCursor, CloseSessionCommand, SendObservation};

use super::{ProcessLivePort, WorkerCommand, WorkerReply};

impl LiveRuntimePort for ProcessLivePort {
    type ZeroProof = super::WorkerZeroProof;
    fn begin_native_rpc(
        &mut self,
        intent: &sage_acp_core::NativeRpcIntent,
        deadline: Instant,
        completion: NativeRpcCompletionSink,
    ) -> Result<(), HostError> {
        self.begin(
            WorkerCommand::NativeRpc {
                intent: intent.clone(),
                completion,
            },
            deadline,
        )
    }
    fn begin_configure_session(
        &mut self,
        intent: &sage_acp_protocol::session_config::ConfigIntent,
        deadline: Instant,
        completion: ConfigCompletionSink,
    ) -> Result<(), HostError> {
        self.begin(
            WorkerCommand::ConfigureSession {
                intent: intent.clone(),
                completion,
            },
            deadline,
        )
    }

    fn abandon_configuration(&mut self, deadline: Instant) {
        ProcessLivePort::abandon_configuration(self, deadline);
    }

    fn owner(&self) -> &RuntimeOwner {
        &self.owner
    }

    fn resolve_permission(
        &mut self,
        owner: &RuntimeOwner,
        request_id: &SageServerRequestId,
        decision: PermissionDecision,
    ) -> Result<(), HostError> {
        self.call(WorkerCommand::ResolvePermission {
            owner: owner.clone(),
            request_id: request_id.clone(),
            decision,
        })?
        .unit()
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
    ) -> Result<LiveWrite, HostError> {
        match self.call(WorkerCommand::DispatchPrompt {
            owner: owner.clone(),
            turn_id: turn_id.clone(),
        })? {
            WorkerReply::Write(write) => Ok(write),
            _ => Err(HostError::State),
        }
    }

    fn dispatch_steer(&mut self, intent: &HostSteerIntent) -> Result<(), HostError> {
        let (sender, response) = std::sync::mpsc::sync_channel(1);
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        self.begin_steer(
            intent,
            deadline,
            SteerCompletionSink::new(move |result| {
                let _ = sender.send(result);
            }),
        )?;
        response
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| HostError::SteerOutcomeUnknown)?
    }

    fn begin_steer(
        &mut self,
        intent: &HostSteerIntent,
        deadline: Instant,
        completion: SteerCompletionSink,
    ) -> Result<(), HostError> {
        self.mailbox
            .submit_worker_until(
                WorkerCommand::Steer {
                    intent: intent.clone(),
                    completion,
                },
                deadline,
            )
            .map_err(super::support::map_mailbox)?;
        Ok(())
    }

    fn observe_send(
        &mut self,
        owner: &RuntimeOwner,
        turn_id: &SageTurnId,
        observation: SendObservation,
    ) -> Result<(), HostError> {
        self.call(WorkerCommand::ObserveSend {
            owner: owner.clone(),
            turn_id: turn_id.clone(),
            observation,
        })?
        .unit()
    }

    fn begin_cancel(&mut self, intent: &HostCancelIntent) -> Result<(), HostError> {
        self.call(WorkerCommand::BeginCancel(intent.clone()))?
            .unit()
    }

    fn dispatch_cancel(&mut self, intent: &HostCancelIntent) -> Result<(), HostError> {
        self.call(WorkerCommand::DispatchCancel(intent.clone()))?
            .unit()
    }

    fn accept_terminal(&mut self, cursor: &AdapterTurnCursor) -> Result<(), HostError> {
        self.call(WorkerCommand::AcceptTerminal {
            owner: self.owner.clone(),
            cursor: cursor.clone(),
        })?
        .unit()
    }

    fn accept_latest_completed(&mut self) -> Result<(), HostError> {
        self.call(WorkerCommand::AcceptLatestCompleted)?.unit()
    }

    fn begin_close(&mut self, command: &CloseSessionCommand) -> Result<(), HostError> {
        self.call(WorkerCommand::BeginClose(command.clone()))?
            .unit()
    }

    fn wait_zero(&mut self, owner: &RuntimeOwner) -> Result<Self::ZeroProof, HostError> {
        match self.call(WorkerCommand::WaitZero {
            owner: owner.clone(),
        })? {
            WorkerReply::Zero(proof) => Ok(proof),
            _ => Err(HostError::State),
        }
    }

    fn finalize_close(
        &mut self,
        command: &CloseSessionCommand,
        proof: Self::ZeroProof,
    ) -> Result<(), (HostError, Self::ZeroProof)> {
        let retained = proof.clone();
        self.call(WorkerCommand::FinalizeClose {
            command: command.clone(),
            proof,
        })
        .and_then(WorkerReply::unit)
        .map_err(|error| (error, retained))
    }

    fn begin_park(&mut self) -> Result<(), HostError> {
        self.call(WorkerCommand::BeginPark)?.unit()
    }

    fn park_zero(&mut self, deadline: Instant) -> Result<(), HostError> {
        match self.call_until(
            WorkerCommand::WaitZero {
                owner: self.owner.clone(),
            },
            deadline,
        ) {
            Ok(WorkerReply::Zero(_)) => {
                #[cfg(any(test, feature = "test-support"))]
                if std::mem::take(&mut self.finish_park_failure) {
                    return Err(HostError::Deadline);
                }
                match self.call_until(
                    WorkerCommand::ParkAfterZero {
                        owner: self.owner.clone(),
                    },
                    deadline,
                ) {
                    Ok(WorkerReply::Unit) | Err(HostError::Closed | HostError::State) => Ok(()),
                    Ok(_) => Err(HostError::State),
                    Err(error) => Err(error),
                }
            }
            Err(HostError::Closed | HostError::State) => Ok(()),
            Ok(_) => Err(HostError::State),
            Err(error) => Err(error),
        }
    }

    fn shutdown(&mut self, deadline: Instant) -> Result<(), HostError> {
        match self.call_until(WorkerCommand::Shutdown, deadline) {
            Ok(WorkerReply::Unit) | Err(HostError::Closed) => self.join_if_managed(deadline),
            Err(error) => self.finish_shutdown_join(error, deadline),
            Ok(_) => Err(HostError::State),
        }
    }
}

impl ProcessLivePort {
    fn begin(&self, command: WorkerCommand, deadline: Instant) -> Result<(), HostError> {
        self.mailbox
            .submit_worker_until(command, deadline)
            .map_err(super::support::map_mailbox)?
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => HostError::Deadline,
                RecvTimeoutError::Disconnected => HostError::Closed,
            })??
            .unit()
    }

    pub(crate) fn abandon_configuration(&self, deadline: Instant) {
        let command = WorkerCommand::AbandonConfiguration {
            owner: self.owner.clone(),
        };
        if deadline > Instant::now() {
            if let Ok(response) = self.mailbox.submit_worker_until(command, deadline) {
                let _ = response.recv_timeout(deadline.saturating_duration_since(Instant::now()));
            }
        } else {
            let _ = self.mailbox.submit_worker(command);
        }
    }

    fn finish_shutdown_join(
        &mut self,
        error: HostError,
        deadline: Instant,
    ) -> Result<(), HostError> {
        match error {
            HostError::Deadline | HostError::Closed => match self.managed_runner.as_ref() {
                Some(runner) => runner.join_before(deadline),
                None => Err(error),
            },
            error => Err(error),
        }
    }

    fn join_if_managed(&mut self, deadline: Instant) -> Result<(), HostError> {
        match self.managed_runner.as_ref() {
            Some(runner) => runner.join_before(deadline),
            None => Ok(()),
        }
    }
}
