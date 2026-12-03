use crate::acp::{
    bindings::adapter::{HarnessAdapter, ResourceMapper},
    runtime::{AdapterBatchJournal, AdapterPumpError},
};

use super::super::{
    DriverError, ProcessTreeControl, StdinTransport, TeardownCause, TeardownDetail, TreeLeaseOwner,
    types::tree_exit,
};
use super::{DriverState, ProcessAdapterDriver};

fn pump_error_summary(error: &AdapterPumpError) -> &'static str {
    match error {
        AdapterPumpError::Intent => "adapter event or command has stale or foreign intent",
        AdapterPumpError::NoActiveTurn => "there is no exact active turn for cancellation",
        AdapterPumpError::TeardownRequired => "adapter runtime tore down fail closed",
        AdapterPumpError::BatchCapacity => "adapter batch exceeded a frozen count or byte limit",
        AdapterPumpError::Backpressure => "adapter egress is backpressured at capacity",
        AdapterPumpError::Journal(_) => "durable adapter journal failed",
        AdapterPumpError::BootstrapRequired => "projection ownership changed",
        AdapterPumpError::RecoveryRequired => "projection delivery failed",
        AdapterPumpError::Frame(_) => "harness sent a malformed protocol frame",
        AdapterPumpError::Refused(_) => "harness refused the request",
        AdapterPumpError::Adapter(
            crate::acp::bindings::adapter::AdapterRuntimeError::HarnessTurnRefused,
        ) => crate::acp::runtime::adapter_pump::JOINED_TURN_REFUSED,
        AdapterPumpError::Adapter(_) => "harness adapter rejected the exchange",
    }
}

impl<A, J, R, T, C, L> ProcessAdapterDriver<A, J, R, T, C, L>
where
    A: HarnessAdapter,
    J: AdapterBatchJournal,
    R: ResourceMapper,
    T: StdinTransport,
    C: ProcessTreeControl,
    L: TreeLeaseOwner,
{
    pub(crate) fn request_host_termination(&mut self) -> Result<(), DriverError> {
        self.end_by_host(false)
    }

    /// A close Sage chose: the harness is left the exit grace to finish on its own.
    pub(crate) fn request_host_close(&mut self) -> Result<(), DriverError> {
        self.end_by_host(true)
    }

    fn end_by_host(&mut self, graceful: bool) -> Result<(), DriverError> {
        match self.state {
            DriverState::Running => {
                self.transport.close();
                let reason = tree_exit(TeardownCause::HostTermination);
                if graceful {
                    self.control.request_graceful_termination(reason)
                } else {
                    self.control.request_termination(reason)
                }
                .map_err(|_| DriverError::Tree)?;
                self.state = DriverState::TeardownRequired(TeardownCause::HostTermination);
                Ok(())
            }
            DriverState::TeardownRequired(TeardownCause::HostTermination) => Ok(()),
            DriverState::TeardownRequired(ref cause) => {
                Err(DriverError::TeardownRequired(cause.clone()))
            }
        }
    }

    pub(crate) fn title_started(&mut self) {
        if matches!(self.state, DriverState::Running) {
            self.pump.title_started();
        }
    }

    pub(crate) fn title_poll_deadline_millis(&self) -> Option<i64> {
        self.pump
            .title_pending()
            .then(|| self.clock.now_millis().saturating_add(100))
    }

    pub(crate) fn poll_title(&mut self) -> Result<(), DriverError> {
        self.ensure_running()?;
        self.pump
            .poll_title(false, &mut self.transport)
            .map(|_| ())
            .map_err(|error| {
                self.latch(
                    if error == crate::acp::runtime::HostError::DeliveryUnknown {
                        TeardownCause::DeliveryUnknown
                    } else {
                        TeardownCause::PumpFailure
                    },
                )
            })
    }

    pub(crate) fn teardown_cause(&self) -> Option<TeardownCause> {
        match self.state {
            DriverState::Running => None,
            DriverState::TeardownRequired(ref cause) => Some(cause.clone()),
        }
    }

    pub(crate) fn terminal_outcome(
        &self,
    ) -> Option<sage_acp_protocol::lifecycle::TurnTerminalOutcome> {
        let cause = self.teardown_cause()?;
        let reason = sage_acp_protocol::lifecycle::TurnTerminalReason::from(cause.clone());
        let message = match (&cause, self.teardown_detail) {
            (TeardownCause::RefusedVersion { observed }, _) => {
                crate::acp::runtime::terminal_detail::refused_version(observed.as_str(), &[])
            }
            (_, Some(TeardownDetail::Exit(exit))) => {
                crate::acp::runtime::terminal_detail::harness_exited_with_error(
                    exit,
                    self.harness_error.as_deref(),
                )
            }
            (_, Some(TeardownDetail::Summary(summary))) => {
                crate::acp::runtime::terminal_detail::protocol_error(summary)
            }
            (_, Some(TeardownDetail::Frame(failure))) => {
                crate::acp::runtime::terminal_detail::protocol_error(&failure.summary())
            }
            (_, None) => None,
        };
        Some(sage_acp_protocol::lifecycle::TurnTerminalOutcome {
            reason,
            message,
            remediation: None,
            resets_at_ms: None,
        })
    }

    /// Where the current turn began on the harness's stderr.
    pub(crate) fn stderr_watermark(&self) -> Option<u64> {
        self.stderr_watermark
    }

    pub(crate) fn teardown_exit(&self) -> Option<crate::acp::process::TreeExit> {
        match (self.teardown_cause(), self.teardown_detail) {
            (Some(_), Some(TeardownDetail::Exit(exit))) => Some(exit),
            (Some(cause), _) => Some(tree_exit(cause)),
            (None, _) => None,
        }
    }

    pub(super) fn ensure_running(&self) -> Result<(), DriverError> {
        match self.state {
            DriverState::Running => Ok(()),
            DriverState::TeardownRequired(ref cause) => {
                Err(DriverError::TeardownRequired(cause.clone()))
            }
        }
    }

    /// Fails the active turn whose prompt the harness refused for sign-in
    /// before it was written, so releasing the runtime afterwards finds the
    /// turn already settled with the harness's reason.
    pub(crate) async fn fail_unwritten_prompt_for_sign_in(
        &mut self,
        now_millis: i64,
    ) -> Result<(), DriverError> {
        match self
            .pump
            .fail_unwritten_prompt_for_sign_in(now_millis)
            .await
        {
            Ok(()) => Ok(()),
            Err(error) => Err(self.pump_error(error)),
        }
    }

    pub(super) fn pump_error(&mut self, error: AdapterPumpError) -> DriverError {
        if matches!(
            error,
            AdapterPumpError::Journal(crate::acp::runtime::PumpJournalError::CommitUnknown)
        ) {
            self.durable_mutation_unknown = true;
        }
        if self.pending_exit.is_some() {
            return self
                .latch_pending_exit()
                .unwrap_or_else(|| self.latch(TeardownCause::ProcessExit));
        }
        if let AdapterPumpError::Refused(refusal) = error {
            return DriverError::Refused(refusal);
        }
        if let AdapterPumpError::Adapter(adapter_error) = &error
            && let Some(nonfatal_refusal) =
                crate::acp::runtime::NonfatalRefusal::from_adapter(adapter_error)
        {
            return DriverError::Refused(nonfatal_refusal);
        }
        let summary = pump_error_summary(&error);
        let (cause, detail) = match error {
            AdapterPumpError::Frame(failure) => (
                TeardownCause::ProtocolFailure,
                Some(TeardownDetail::Frame(failure)),
            ),
            AdapterPumpError::Adapter(
                crate::acp::bindings::adapter::AdapterRuntimeError::MandatoryDenyTeardown,
            ) => (
                TeardownCause::MandatoryDenyFailure,
                Some(TeardownDetail::Summary(summary)),
            ),
            _ => (
                TeardownCause::PumpFailure,
                Some(TeardownDetail::Summary(summary)),
            ),
        };
        self.latch_detailed(cause, detail)
    }

    pub(super) fn latch(&mut self, cause: TeardownCause) -> DriverError {
        self.latch_detailed(cause, None)
    }

    pub(super) fn latch_detailed(
        &mut self,
        cause: TeardownCause,
        detail: Option<TeardownDetail>,
    ) -> DriverError {
        if matches!(self.state, DriverState::Running) {
            self.transport.close();
            if self
                .pending_exit
                .as_ref()
                .is_none_or(|pending| pending.exit.is_none())
            {
                let _ = self.control.request_termination(tree_exit(cause.clone()));
            }
            self.state = DriverState::TeardownRequired(cause.clone());
            self.teardown_detail = detail;
        }
        DriverError::TeardownRequired(self.teardown_cause().unwrap_or(cause))
    }
}
