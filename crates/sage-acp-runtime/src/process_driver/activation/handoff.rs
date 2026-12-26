use crate::RunnerProcessControl;
use crate::{ProcessTreeControl, StdinTransport};
use std::time::Instant;

use crate::ActivationJournal;
use sage_acp_core::TreeExit;

use super::{ActivationDriverError, ActivationProcessDriver, State};
use crate::process_driver::{
    DriverMailbox, HarnessProcess,
    activation_parts::{
        ActivationDriverHandoff, ActivationRebindFailure, ActivationZeroProcessHandoff,
        CompletedActivationDriverParts,
    },
};

impl<H: HarnessProcess, J: ActivationJournal> ActivationProcessDriver<H, J> {
    pub(crate) fn completion_ready(&self, mailbox: &DriverMailbox) -> bool {
        self.state == State::Running
            && self.pending_exit.is_none()
            && mailbox.is_activation_handoff_ready()
            && self.pump.completion_ready()
    }

    pub(crate) fn try_into_idle_parts(
        mut self,
        mailbox: &DriverMailbox,
    ) -> ActivationDriverHandoff<CompletedActivationDriverParts<H, J>, Self> {
        if !self.completion_ready(mailbox) {
            return Err(self.kept(ActivationDriverError::NotReusable));
        }
        match self.pump.try_into_idle_parts() {
            Ok(parts) => Ok(CompletedActivationDriverParts {
                parts,
                idle_decoder: sage_acp_core::IncrementalFrameDecoder::new(),
                transport: self.transport,
                control: self.control,
                owner: self.owner,
                clock: self.clock,
            }),
            Err(pump) => {
                self.pump = *pump;
                Err(self.kept(ActivationDriverError::NotReusable))
            }
        }
    }

    fn kept(self, error: ActivationDriverError) -> Box<ActivationRebindFailure<Self>> {
        Box::new(ActivationRebindFailure {
            driver: self,
            error,
        })
    }
}

impl<H: HarnessProcess<Tree: RunnerProcessControl>, J: ActivationJournal>
    ActivationProcessDriver<H, J>
{
    pub(crate) fn clone_control(&self) -> H::Tree {
        self.control.clone()
    }

    pub(crate) fn take_projection_recovery_before(
        mut self,
        deadline: Instant,
    ) -> ActivationDriverHandoff<ActivationZeroProcessHandoff<H, J>, Self> {
        if self.state != State::ProjectionRecovery {
            return Err(self.kept(ActivationDriverError::NotReusable));
        }
        self.transport.close();
        let _ = self.control.request_termination(TreeExit::ParentShutdown);
        self.pending_exit = None;
        self.take_stopped_before(deadline)
    }

    pub fn take_zero_process_handoff_before(
        self,
        deadline: Instant,
    ) -> ActivationDriverHandoff<ActivationZeroProcessHandoff<H, J>, Self> {
        if !matches!(self.state, State::Teardown(_)) {
            return Err(self.kept(ActivationDriverError::Tree));
        }
        self.take_stopped_before(deadline)
    }

    fn take_stopped_before(
        mut self,
        deadline: Instant,
    ) -> ActivationDriverHandoff<ActivationZeroProcessHandoff<H, J>, Self> {
        let Ok((_, proof)) = self.control.wait_zero_before(deadline) else {
            return Err(self.kept(ActivationDriverError::Tree));
        };
        match self.pump.try_into_stopped_parts() {
            Ok(parts) => Ok(ActivationZeroProcessHandoff { parts, proof }),
            Err(pump) => {
                self.pump = *pump;
                Err(self.kept(ActivationDriverError::NotReusable))
            }
        }
    }
}
