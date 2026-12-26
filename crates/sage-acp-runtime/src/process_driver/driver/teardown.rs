use crate::{
    AdapterBatchJournal, AdapterPumpError, ProcessTreeControl, PumpJournalError, StdinTransport,
};

use super::super::{
    DriverError, HarnessProcess, TeardownCause, TeardownDetail, TreeLeaseOwner,
    types::{StructuredTeardown, tree_exit},
};
use super::{DriverState, ProcessAdapterDriver};

fn structured_pump_error(error: &AdapterPumpError) -> StructuredTeardown {
    use sage_acp_core::AdapterRuntimeError as Refusal;
    let limits = &sage_core::limits::LIMITS;
    let (class, resource, limit, summary) = match error {
        AdapterPumpError::Intent | AdapterPumpError::PermissionWithdrawn => (
            "staleIntent",
            None,
            None,
            "adapter event or command has stale or foreign intent",
        ),
        AdapterPumpError::NoActiveTurn => (
            "noActiveTurn",
            Some("turn"),
            None,
            "there is no exact active turn for cancellation",
        ),
        AdapterPumpError::TeardownRequired(reason) => {
            (reason.class(), reason.resource(), None, reason.summary())
        }
        AdapterPumpError::BatchCapacity => (
            "batchCapacity",
            Some("batch"),
            Some(limits.queues.journal_bytes_per_transaction),
            "adapter batch exceeded a frozen count or byte limit",
        ),
        AdapterPumpError::Backpressure => (
            "backpressure",
            Some("egress"),
            Some(limits.queues.egress_bytes),
            "adapter egress is backpressured at capacity",
        ),
        AdapterPumpError::Journal(error) => (
            match error {
                PumpJournalError::CommitUnknown => "journalCommitUnknown",
                PumpJournalError::Rejected(reason) => reason.as_str(),
            },
            Some("journal"),
            None,
            "durable adapter journal failed",
        ),
        AdapterPumpError::BootstrapRequired => (
            "bootstrapRequired",
            Some("projection"),
            None,
            "projection ownership changed",
        ),
        AdapterPumpError::RecoveryRequired => (
            "recoveryRequired",
            Some("projection"),
            None,
            "projection delivery failed",
        ),
        AdapterPumpError::Frame(_) => (
            "frame",
            Some("wire"),
            Some(limits.wire.frame_bytes),
            "harness sent a malformed protocol frame",
        ),
        AdapterPumpError::Refused(_) => ("refused", None, None, "harness refused the request"),
        AdapterPumpError::Adapter(Refusal::HarnessTurnRefused) => (
            "harnessTurnRefused",
            Some("turn"),
            None,
            crate::adapter_pump::JOINED_TURN_REFUSED,
        ),
        AdapterPumpError::Adapter(Refusal::ReplyUndeliverable) => (
            "replyUndeliverable",
            Some("egress"),
            None,
            "harness reply could not be delivered",
        ),
        AdapterPumpError::Adapter(Refusal::MandatoryDenyTeardown) => (
            "mandatoryDenyTeardown",
            Some("permissions"),
            None,
            "harness adapter rejected the exchange",
        ),
        AdapterPumpError::Adapter(_) => (
            "adapterError",
            Some("adapter"),
            None,
            "harness adapter rejected the exchange",
        ),
    };
    StructuredTeardown {
        class,
        resource,
        limit,
        summary,
    }
}

impl<H: HarnessProcess, J: AdapterBatchJournal, L: TreeLeaseOwner> ProcessAdapterDriver<H, J, L> {
    pub fn request_host_termination(&mut self) -> Result<(), DriverError> {
        self.end_by_host(false)
    }

    pub(crate) fn request_host_close(&mut self) -> Result<(), DriverError> {
        self.end_by_host(true)
    }

    fn end_by_host(&mut self, graceful: bool) -> Result<(), DriverError> {
        match self.state {
            DriverState::Running => {
                self.transport.close();
                let reason = tree_exit(TeardownCause::HostTermination);
                if graceful {
                    self.control
                        .request_graceful_termination(reason, sage_acp_core::EXIT_GRACE)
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
        self.pump.title_poll_after().map(|after| {
            let after = i64::try_from(after.as_millis()).unwrap_or(i64::MAX);
            self.clock.now_millis().saturating_add(after)
        })
    }

    pub(crate) fn poll_title(&mut self) -> Result<(), DriverError> {
        self.ensure_running()?;
        self.pump
            .poll_title(false, &mut self.transport)
            .map(|_| ())
            .map_err(|error| {
                self.latch(if error == crate::HostError::DeliveryUnknown {
                    TeardownCause::DeliveryUnknown
                } else {
                    TeardownCause::PumpFailure
                })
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
        let (message, remediation) = match (&cause, self.teardown_detail) {
            (TeardownCause::RefusedVersion { observed }, _) => {
                (sage_acp_core::refused_version(observed.as_str(), &[]), None)
            }
            (_, Some(TeardownDetail::Exit(exit))) => (
                sage_acp_core::harness_exited_with_error(exit, self.harness_error.as_deref()),
                None,
            ),
            (_, Some(TeardownDetail::Structured(structured))) => (
                sage_acp_core::protocol_error(&structured.message()),
                sage_acp_core::remediation(structured.remediation()),
            ),
            (_, Some(TeardownDetail::Frame(failure))) => (
                sage_acp_core::protocol_error(&failure.summary()),
                sage_acp_core::remediation(Some(
                    "Retry the turn; if it repeats, check the harness version.",
                )),
            ),
            (_, None) => (None, None),
        };
        Some(sage_acp_protocol::lifecycle::TurnTerminalOutcome {
            reason,
            message,
            remediation,
            resets_at_ms: None,
        })
    }

    pub(crate) fn stderr_watermark(&self) -> Option<u64> {
        self.stderr_watermark
    }

    pub(crate) fn teardown_exit(&self) -> Option<sage_acp_core::TreeExit> {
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

    pub(crate) async fn fail_unwritten_prompt_for_sign_in(
        &mut self,
        now_millis: i64,
    ) -> Result<(), DriverError> {
        self.pump
            .fail_unwritten_prompt_for_sign_in(now_millis)
            .await
            .map_err(|error| self.pump_error(error))
    }

    pub(super) fn pump_error(&mut self, error: AdapterPumpError) -> DriverError {
        if matches!(
            error,
            AdapterPumpError::Journal(crate::PumpJournalError::CommitUnknown)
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
            && let Some(nonfatal_refusal) = crate::NonfatalRefusal::from_adapter(adapter_error)
        {
            return DriverError::Refused(nonfatal_refusal);
        }
        if let AdapterPumpError::Frame(failure) = error {
            let detail = TeardownDetail::Frame(failure);
            return self.latch_detailed(TeardownCause::ProtocolFailure, Some(detail));
        }
        let cause = match error {
            AdapterPumpError::Adapter(
                sage_acp_core::AdapterRuntimeError::MandatoryDenyTeardown,
            ) => TeardownCause::MandatoryDenyFailure,
            _ => TeardownCause::PumpFailure,
        };
        let detail = TeardownDetail::Structured(structured_pump_error(&error));
        self.latch_detailed(cause, Some(detail))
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
            log_teardown_latch(&cause, detail.as_ref());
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

fn log_teardown_latch(cause: &TeardownCause, detail: Option<&TeardownDetail>) {
    let (class, resource, limit, summary) = match detail {
        Some(TeardownDetail::Structured(structured)) => (
            structured.class,
            structured.resource,
            structured.limit,
            Some(structured.summary.to_owned()),
        ),
        Some(TeardownDetail::Frame(failure)) => {
            ("frame", Some("wire"), None, Some(failure.summary()))
        }
        Some(TeardownDetail::Exit(exit)) => (
            "processExit",
            Some("process"),
            None,
            Some(format!("{exit:?}")),
        ),
        None => ("unspecified", None, None, None),
    };
    tracing::warn!(
        teardown_cause = ?cause,
        teardown_class = class,
        teardown_resource = resource.unwrap_or("none"),
        teardown_limit = limit,
        summary,
        "ACP process driver latched teardown"
    );
}
