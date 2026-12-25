use crate::RunnerProcessControl;
use crate::{ProcessTreeControl, StdinTransport};
use std::time::Instant;

use crate::ActivationJournal;
use sage_acp_core::TreeExit;
use sage_process::error::LaunchError;

use super::{ActivationDriverError, ActivationProcessDriver, State};
use crate::process_driver::{
    DriverMailbox, HarnessProcess, ZeroProofOf,
    activation_parts::{
        ActivationDriverHandoff, ActivationProjectionRecoveryHandoff, ActivationRebindFailure,
        ActivationZeroProcessHandoff, CompletedActivationDriverParts,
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
        self,
        mailbox: &DriverMailbox,
    ) -> ActivationDriverHandoff<CompletedActivationDriverParts<H, J>, Self> {
        if !self.completion_ready(mailbox) {
            return Err(Box::new(ActivationRebindFailure {
                driver: self,
                error: ActivationDriverError::NotReusable,
            }));
        }
        let Self {
            pump,
            transport,
            control,
            owner,
            clock,
            ..
        } = self;
        match pump.try_into_idle_parts() {
            Ok(parts) => Ok(CompletedActivationDriverParts {
                parts,
                idle_decoder: sage_acp_core::IncrementalFrameDecoder::new(),
                transport,
                control,
                owner,
                clock,
            }),
            Err(error) => {
                let (pump, _) = *error;
                Err(Box::new(ActivationRebindFailure {
                    driver: Self {
                        pump,
                        transport,
                        control,
                        owner,
                        clock,
                        state: State::Running,
                        first_delivery_unknown: None,
                        pending_exit: None,
                    },
                    error: ActivationDriverError::NotReusable,
                }))
            }
        }
    }

    fn take_zero_process_handoff_after(
        self,
        wait_zero: impl FnOnce(&H::Tree) -> Result<(TreeExit, ZeroProofOf<H>), LaunchError>,
    ) -> ActivationDriverHandoff<ActivationZeroProcessHandoff<H, J>, Self> {
        let cause = match self.state {
            State::Teardown(cause) => cause,
            _ => {
                return Err(Box::new(ActivationRebindFailure {
                    driver: self,
                    error: ActivationDriverError::Tree,
                }));
            }
        };
        let Self {
            pump,
            control,
            owner,
            first_delivery_unknown,
            pending_exit,
            transport,
            clock,
            ..
        } = self;
        let (_exit, proof) = match wait_zero(&control) {
            Ok(value) => value,
            Err(_) => {
                return Err(Box::new(ActivationRebindFailure {
                    driver: Self {
                        pump,
                        transport,
                        control,
                        owner,
                        clock,
                        state: State::Teardown(cause),
                        first_delivery_unknown,
                        pending_exit,
                    },
                    error: ActivationDriverError::Tree,
                }));
            }
        };
        match pump.try_into_teardown_parts() {
            Ok(parts) => Ok(ActivationZeroProcessHandoff {
                parts,
                proof,
                #[cfg(test)]
                _first_delivery_unknown: first_delivery_unknown,
            }),
            Err(error) => {
                let (pump, _) = *error;
                Err(Box::new(ActivationRebindFailure {
                    driver: Self {
                        pump,
                        transport,
                        control,
                        owner,
                        clock,
                        state: State::Teardown(cause),
                        first_delivery_unknown,
                        pending_exit,
                    },
                    error: ActivationDriverError::NotReusable,
                }))
            }
        }
    }
}

impl<H: HarnessProcess<Tree: RunnerProcessControl>, J: ActivationJournal>
    ActivationProcessDriver<H, J>
{
    pub(crate) fn clone_control(&self) -> H::Tree {
        self.control.clone()
    }

    pub(crate) fn take_projection_recovery_before(
        self,
        deadline: Instant,
    ) -> ActivationDriverHandoff<ActivationProjectionRecoveryHandoff<H, J>, Self> {
        if self.state != State::ProjectionRecovery {
            return Err(Box::new(ActivationRebindFailure {
                driver: self,
                error: ActivationDriverError::NotReusable,
            }));
        }
        let Self {
            pump,
            mut transport,
            control,
            owner,
            clock,
            first_delivery_unknown,
            ..
        } = self;
        transport.close();
        let _ = control.request_termination(TreeExit::ParentShutdown);
        let (_, proof) = match control.wait_zero_before(deadline) {
            Ok(value) => value,
            Err(_) => {
                return Err(Box::new(ActivationRebindFailure {
                    driver: Self {
                        pump,
                        transport,
                        control,
                        owner,
                        clock,
                        state: State::ProjectionRecovery,
                        first_delivery_unknown,
                        pending_exit: None,
                    },
                    error: ActivationDriverError::Tree,
                }));
            }
        };
        match pump.try_into_recovery_parts() {
            Ok(parts) => Ok(ActivationProjectionRecoveryHandoff { parts, proof }),
            Err(error) => {
                let (pump, _) = *error;
                Err(Box::new(ActivationRebindFailure {
                    driver: Self {
                        pump,
                        transport,
                        control,
                        owner,
                        clock,
                        state: State::ProjectionRecovery,
                        first_delivery_unknown,
                        pending_exit: None,
                    },
                    error: ActivationDriverError::NotReusable,
                }))
            }
        }
    }

    pub fn take_zero_process_handoff_before(
        self,
        deadline: Instant,
    ) -> ActivationDriverHandoff<ActivationZeroProcessHandoff<H, J>, Self> {
        self.take_zero_process_handoff_after(|control| control.wait_zero_before(deadline))
    }
}
