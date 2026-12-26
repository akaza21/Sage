use super::*;
use sage_core::sync::lock;

impl RuntimeHost {
    pub(crate) fn try_notify_turn_started(
        &self,
        owner: RuntimeOwner,
        turn_id: sage_acp_protocol::contract::SageTurnId,
    ) -> Result<StartNotification, HostError> {
        if self.lifecycle.load(Ordering::Acquire) != HOST_RUNNING {
            return Err(HostError::Closed);
        }
        let command = HostCommand::TurnStarted { owner, turn_id };
        let deadline = Instant::now() + self.response_timeout(&command);
        let response = self.push(command, deadline)?;
        Ok(StartNotification { response, deadline })
    }

    pub(crate) fn try_notify_terminal(
        &self,
        owner: RuntimeOwner,
        cursor: AdapterTurnCursor,
    ) -> Result<TerminalNotification, HostError> {
        self.ensure_running()?;
        let command = HostCommand::Terminal { owner, cursor };
        let timeout = self.response_timeout(&command);
        if timeout.is_zero() {
            self.fail_deadline();
            return Err(HostError::Deadline);
        }
        let deadline = Instant::now() + timeout;
        let response = self.push(command, deadline)?;
        Ok(TerminalNotification { response, deadline })
    }

    fn push(
        &self,
        command: HostCommand,
        deadline: Instant,
    ) -> Result<mpsc::Receiver<Result<HostReply, HostError>>, HostError> {
        let (reply, response) = mpsc::sync_channel(1);
        self.mailbox.try_push(Envelope {
            command,
            reply,
            deadline,
        })?;
        Ok(response)
    }

    fn ensure_running(&self) -> Result<(), HostError> {
        match self.lifecycle.load(Ordering::Acquire) {
            HOST_RUNNING => Ok(()),
            HOST_SHUTDOWN_ACKNOWLEDGED | HOST_JOINED => Err(HostError::Closed),
            _ => Err(HostError::RecoveryRequired),
        }
    }

    pub(super) fn outcome(&self, command: HostCommand) -> Result<HostOutcome, HostError> {
        self.submit(command)?.outcome()
    }

    pub(in crate::runtime_host) fn outcome_until(
        &self,
        command: HostCommand,
        deadline: Instant,
    ) -> Result<HostOutcome, HostError> {
        self.submit_until(command, deadline)?.outcome()
    }

    pub(super) fn submit(&self, command: HostCommand) -> Result<HostReply, HostError> {
        let timeout = self.response_timeout(&command);
        self.submit_until(command, Instant::now() + timeout)
    }

    pub(in crate::runtime_host) fn submit_until(
        &self,
        command: HostCommand,
        deadline: Instant,
    ) -> Result<HostReply, HostError> {
        let actor_settles_deadline = matches!(
            &command,
            HostCommand::ConfigureSession(_)
                | HostCommand::ConfigureNextTurn(_)
                | HostCommand::NativeRpc(_)
                | HostCommand::Steer(_)
        );
        let steer = matches!(&command, HostCommand::Steer(_));
        self.ensure_running()?;
        if Instant::now() >= deadline {
            if actor_settles_deadline && !steer {
                return Err(HostError::NotDispatched);
            }
            self.fail_deadline();
            return Err(HostError::Deadline);
        }
        let response = self.push(command, deadline)?;
        match response.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(reply) => reply,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if !actor_settles_deadline {
                    self.fail_deadline();
                }
                Err(if steer {
                    HostError::SteerOutcomeUnknown
                } else {
                    HostError::Deadline
                })
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                self.lifecycle.store(HOST_AWAITING_EXIT, Ordering::Release);
                self.mailbox.close();
                Err(HostError::Closed)
            }
        }
    }

    pub(super) fn fail_deadline(&self) {
        let _ = self.lifecycle.compare_exchange(
            HOST_RUNNING,
            HOST_AWAITING_EXIT,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
        self.mailbox.close();
    }

    pub(super) fn response_timeout(&self, command: &HostCommand) -> Duration {
        #[cfg(any(test, feature = "test-support"))]
        if let Some(timeout) = self.timeout_override
            && !self.timeout_override_suspended.load(Ordering::Acquire)
        {
            return timeout;
        }
        Duration::from_millis(command.deadline_millis())
    }

    pub(in crate::runtime_host) fn join_before(&self, deadline: Instant) -> Result<(), HostError> {
        let mut thread = lock(&self.thread);
        let Some(worker) = thread.as_mut() else {
            return Ok(());
        };
        let result = match worker.wait(deadline.saturating_duration_since(Instant::now())) {
            Ok(()) => Ok(()),
            Err(ThreadWaitError::Timeout) => return Err(HostError::Deadline),
            Err(ThreadWaitError::Panicked) => Err(HostError::Unavailable),
        };
        *thread = None;
        self.lifecycle.store(HOST_JOINED, Ordering::Release);
        result
    }
}
