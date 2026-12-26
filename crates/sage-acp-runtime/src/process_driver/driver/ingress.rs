mod diagnostic;

use crate::process_driver::mailbox::ReceiveMode;
use crate::{AdapterBatchJournal, AdapterPumpError, NonfatalRefusal};

use super::{DriverStep, ProcessAdapterDriver};
use crate::process_driver::{
    ControlMessage, DriverError, DriverMailbox, DriverProgress, HarnessProcess, ReaderTerminal,
    TeardownCause, TreeLeaseOwner, WorkerEnvelope,
};

impl DriverStep {
    fn progress(_progress: DriverProgress) -> Self {
        #[cfg(any(test, feature = "test-support"))]
        {
            Self::Progress(_progress)
        }
        #[cfg(not(any(test, feature = "test-support")))]
        Self::Progress()
    }

    fn yield_worker(_progress: DriverProgress, envelope: WorkerEnvelope) -> Self {
        Self::YieldWorker { envelope }
    }
}

impl<H: HarnessProcess, J: AdapterBatchJournal, L: TreeLeaseOwner> ProcessAdapterDriver<H, J, L> {
    #[cfg(any(test, feature = "test-support"))]
    pub async fn run_next(
        &mut self,
        mailbox: &DriverMailbox,
    ) -> Result<DriverProgress, DriverError> {
        match self.run_next_step(mailbox).await? {
            DriverStep::Progress(progress) => Ok(progress),
            DriverStep::YieldWorker { envelope, .. } => {
                envelope.reject(crate::HostError::State);
                Err(DriverError::RejectedIntent)
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) async fn run_next_step(
        &mut self,
        mailbox: &DriverMailbox,
    ) -> Result<DriverStep, DriverError> {
        self.run_next_step_until(mailbox, None).await
    }

    pub(crate) async fn run_next_step_until(
        &mut self,
        mailbox: &DriverMailbox,
        operation_deadline_millis: Option<i64>,
    ) -> Result<DriverStep, DriverError> {
        self.ensure_running()?;
        self.poll_title()?;
        self.settle_due_exit(self.clock.now_millis()).await?;
        let now_millis = self.clock.now_millis();
        let delivered = self
            .pump
            .accept_delivered_answers(now_millis)
            .await
            .map_err(|error| self.pump_error(error))?;
        let expired = self
            .pump
            .poll_request_deadlines(now_millis)
            .await
            .map_err(|error| self.pump_error(error))?;
        if delivered || expired {
            let mut progress = DriverProgress::default();
            self.flush_all_ingress(now_millis, &mut progress).await?;
            return Ok(DriverStep::progress(progress));
        }
        let deadline = [
            self.pump.next_deferred_flush_deadline_millis(),
            self.pump.next_auto_resolution_deadline_millis(),
            self.pump.next_request_deadline_millis(now_millis),
            operation_deadline_millis,
            self.pending_exit_deadline_millis(),
            self.title_poll_deadline_millis(),
        ]
        .into_iter()
        .flatten()
        .min();
        let mode = if self.pump.next_turn_started() {
            ReceiveMode::Control
        } else {
            ReceiveMode::All
        };
        let message = mailbox
            .wait_until(mode, deadline, self.clock.as_ref())
            .map_err(DriverError::Mailbox)?;
        match message {
            Some(message) => {
                let now_millis = self.clock.now_millis();
                self.dispatch_step(message, mailbox, now_millis).await
            }
            None => {
                let now_millis = self.clock.now_millis();
                self.settle_due_exit(now_millis).await?;
                Ok(DriverStep::progress(self.flush_due(now_millis).await?))
            }
        }
    }

    pub(crate) async fn resume_after_worker_control(
        &mut self,
        mailbox: &DriverMailbox,
    ) -> Result<DriverStep, DriverError> {
        self.ensure_running()?;
        self.drain_buffered(mailbox, self.clock.now_millis(), false, None)
            .await
    }

    async fn dispatch_step(
        &mut self,
        message: ControlMessage,
        mailbox: &DriverMailbox,
        now_millis: i64,
    ) -> Result<DriverStep, DriverError> {
        match message {
            ControlMessage::StdoutChunk(chunk) => {
                self.accept_chunk(&chunk, mailbox, now_millis).await
            }
            ControlMessage::Worker(envelope) => Ok(DriverStep::yield_worker(
                DriverProgress::default(),
                envelope,
            )),
            ControlMessage::ReaderTerminal(terminal) => match terminal {
                ReaderTerminal::Eof => {
                    self.observe_reader_eof(now_millis).await?;
                    Ok(DriverStep::progress(DriverProgress::default()))
                }
                ReaderTerminal::Io => Err(self
                    .latch_after_reader_terminal(TeardownCause::ReaderIo, now_millis)
                    .await),
            },
            ControlMessage::ProcessExit(exit) => {
                self.observe_process_exit(exit, now_millis).await?;
                Ok(DriverStep::progress(DriverProgress::default()))
            }
        }
    }

    pub(crate) async fn observe_reader_eof(&mut self, now_millis: i64) -> Result<(), DriverError> {
        if self.pending_exit.is_some() {
            return Err(self.settle_exit(now_millis).await);
        }
        if let Err(err) = self.finish_stdout(now_millis).await {
            tracing::warn!(
                ?err,
                "ACP process driver finish_stdout failed while settling reader EOF"
            );
        }
        self.record_reader_eof(now_millis);
        Ok(())
    }

    pub(crate) async fn observe_process_exit(
        &mut self,
        exit: sage_acp_core::TreeExit,
        now_millis: i64,
    ) -> Result<(), DriverError> {
        let reader_eof_pending = self
            .pending_exit
            .as_ref()
            .is_some_and(|pending| pending.exit.is_none());
        self.record_exit(exit, now_millis);
        if reader_eof_pending {
            return Err(self.settle_exit(now_millis).await);
        }
        Ok(())
    }

    async fn accept_chunk(
        &mut self,
        chunk: &[u8],
        mailbox: &DriverMailbox,
        now_millis: i64,
    ) -> Result<DriverStep, DriverError> {
        let accepted = self
            .pump
            .push_stdout_chunk_deferred(chunk, now_millis)
            .await;
        let accepted = accepted.inspect_err(|error| self.log_rejected_inbound_frame(chunk, error));
        let (produced, refusal) = self.unless_refused(accepted)?;
        self.drain_buffered(mailbox, now_millis, produced, refusal)
            .await
    }

    fn unless_refused(
        &mut self,
        accepted: Result<bool, AdapterPumpError>,
    ) -> Result<(bool, Option<NonfatalRefusal>), DriverError> {
        match accepted {
            Ok(produced) => Ok((produced, None)),
            Err(AdapterPumpError::Refused(refusal)) => Ok((false, Some(refusal))),
            Err(error) => Err(self.pump_error(error)),
        }
    }

    async fn drain_buffered(
        &mut self,
        mailbox: &DriverMailbox,
        now_millis: i64,
        mut produced: bool,
        mut refused: Option<NonfatalRefusal>,
    ) -> Result<DriverStep, DriverError> {
        let mut progress = DriverProgress::default();
        loop {
            if produced {
                progress.accepted_frames += 1;
                self.flush_all_ingress(now_millis, &mut progress).await?;
            }
            if refused.is_some() {
                produced = self
                    .pump
                    .drain_stdout_after_config_rejection(now_millis)
                    .await
                    .map_err(|error| self.pump_error(error))?;
                if produced || self.pump.has_pending_stdout_input() {
                    continue;
                }
                break;
            }
            if let Some(envelope) = self.dispatch_urgent(mailbox).await? {
                return Ok(DriverStep::yield_worker(progress, envelope));
            }
            let drained = self.pump.drain_stdout_deferred(now_millis).await;
            (produced, refused) = self.unless_refused(drained)?;
            if !produced && refused.is_none() {
                break;
            }
        }
        refused.map_or(Ok(DriverStep::progress(progress)), |refusal| {
            Err(DriverError::Refused(refusal))
        })
    }

    pub(super) async fn finish_stdout(&mut self, now_millis: i64) -> Result<(), DriverError> {
        while self
            .pump
            .finish_stdout_deferred(now_millis)
            .await
            .map_err(|error| self.pump_error(error))?
        {
            self.flush_all_ingress(now_millis, &mut DriverProgress::default())
                .await?;
        }
        Ok(())
    }

    async fn flush_due(&mut self, now_millis: i64) -> Result<DriverProgress, DriverError> {
        let mut progress = DriverProgress::default();
        if self
            .pump
            .flush_deferred_if_needed(now_millis)
            .await
            .map_err(|error| self.pump_error(error))?
        {
            progress.deferred_flushes = 1;
            self.flush_all_ingress(now_millis, &mut progress).await?;
        }
        if self
            .pump
            .auto_resolve_due(now_millis)
            .await
            .map_err(|error| self.pump_error(error))?
        {
            self.flush_decisions(now_millis, &mut progress).await?;
        }
        Ok(progress)
    }

    async fn dispatch_urgent(
        &mut self,
        mailbox: &DriverMailbox,
    ) -> Result<Option<WorkerEnvelope>, DriverError> {
        while let Some(control) = mailbox.try_pop_control() {
            match control {
                ControlMessage::ReaderTerminal(_) => {
                    if self.pending_exit.is_some() {
                        return Err(self.settle_exit(self.clock.now_millis()).await);
                    }
                    return Err(self.latch(TeardownCause::ProtocolFailure));
                }
                ControlMessage::ProcessExit(exit) => {
                    self.record_exit(exit, self.clock.now_millis());
                }
                ControlMessage::StdoutChunk(_) => {
                    return Err(self.latch(TeardownCause::ProtocolFailure));
                }
                ControlMessage::Worker(envelope) => return Ok(Some(envelope)),
            }
        }
        Ok(None)
    }
}
