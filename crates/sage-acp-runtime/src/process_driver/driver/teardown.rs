use crate::{AdapterBatchJournal, AdapterPumpError};
use sage_acp_core::{HarnessAdapter, ResourceMapper};

use super::super::{
    DriverError, ProcessTreeControl, StdinTransport, TeardownCause, TeardownDetail, TreeLeaseOwner,
    types::{StructuredTeardown, tree_exit},
};
use super::{DriverState, ProcessAdapterDriver};

fn structured_pump_error(error: &AdapterPumpError) -> StructuredTeardown {
    match error {
        AdapterPumpError::Intent | AdapterPumpError::PermissionWithdrawn => StructuredTeardown {
            class: "staleIntent",
            resource: None,
            limit: None,
            item_kind: None,
            summary: "adapter event or command has stale or foreign intent",
        },
        AdapterPumpError::NoActiveTurn => StructuredTeardown {
            class: "noActiveTurn",
            resource: Some("turn"),
            limit: None,
            item_kind: None,
            summary: "there is no exact active turn for cancellation",
        },
        AdapterPumpError::TeardownRequired(reason) => StructuredTeardown {
            class: reason.class(),
            resource: reason.resource(),
            limit: None,
            item_kind: None,
            summary: reason.summary(),
        },
        AdapterPumpError::BatchCapacity => StructuredTeardown {
            class: "batchCapacity",
            resource: Some("batch"),
            limit: Some(
                sage_core::limits::LIMITS
                    .queues
                    .journal_bytes_per_transaction,
            ),
            item_kind: None,
            summary: "adapter batch exceeded a frozen count or byte limit",
        },
        AdapterPumpError::Backpressure => StructuredTeardown {
            class: "backpressure",
            resource: Some("egress"),
            limit: Some(sage_core::limits::LIMITS.queues.egress_bytes),
            item_kind: None,
            summary: "adapter egress is backpressured at capacity",
        },
        AdapterPumpError::Journal(crate::PumpJournalError::CommitUnknown) => StructuredTeardown {
            class: "journalCommitUnknown",
            resource: Some("journal"),
            limit: None,
            item_kind: None,
            summary: "durable adapter journal failed",
        },
        AdapterPumpError::Journal(crate::PumpJournalError::Rejected(reason)) => {
            StructuredTeardown {
                class: reason.as_str(),
                resource: Some("journal"),
                limit: None,
                item_kind: None,
                summary: "durable adapter journal failed",
            }
        }
        AdapterPumpError::BootstrapRequired => StructuredTeardown {
            class: "bootstrapRequired",
            resource: Some("projection"),
            limit: None,
            item_kind: None,
            summary: "projection ownership changed",
        },
        AdapterPumpError::RecoveryRequired => StructuredTeardown {
            class: "recoveryRequired",
            resource: Some("projection"),
            limit: None,
            item_kind: None,
            summary: "projection delivery failed",
        },
        AdapterPumpError::Frame(_) => StructuredTeardown {
            class: "frame",
            resource: Some("wire"),
            limit: Some(sage_core::limits::LIMITS.wire.frame_bytes),
            item_kind: None,
            summary: "harness sent a malformed protocol frame",
        },
        AdapterPumpError::Refused(_) => StructuredTeardown {
            class: "refused",
            resource: None,
            limit: None,
            item_kind: None,
            summary: "harness refused the request",
        },
        AdapterPumpError::Adapter(sage_acp_core::AdapterRuntimeError::HarnessTurnRefused) => {
            StructuredTeardown {
                class: "harnessTurnRefused",
                resource: Some("turn"),
                limit: None,
                item_kind: None,
                summary: crate::adapter_pump::JOINED_TURN_REFUSED,
            }
        }
        AdapterPumpError::Adapter(sage_acp_core::AdapterRuntimeError::ReplyUndeliverable) => {
            StructuredTeardown {
                class: "replyUndeliverable",
                resource: Some("egress"),
                limit: None,
                item_kind: None,
                summary: "harness reply could not be delivered",
            }
        }
        AdapterPumpError::Adapter(sage_acp_core::AdapterRuntimeError::MandatoryDenyTeardown) => {
            StructuredTeardown {
                class: "mandatoryDenyTeardown",
                resource: Some("permissions"),
                limit: None,
                item_kind: None,
                summary: "harness adapter rejected the exchange",
            }
        }
        AdapterPumpError::Adapter(_) => StructuredTeardown {
            class: "adapterError",
            resource: Some("adapter"),
            limit: None,
            item_kind: None,
            summary: "harness adapter rejected the exchange",
        },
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
        let structured = structured_pump_error(&error);
        let (cause, detail) = match error {
            AdapterPumpError::Frame(failure) => (
                TeardownCause::ProtocolFailure,
                Some(TeardownDetail::Frame(failure)),
            ),
            AdapterPumpError::Adapter(
                sage_acp_core::AdapterRuntimeError::MandatoryDenyTeardown,
            ) => (
                TeardownCause::MandatoryDenyFailure,
                Some(TeardownDetail::Structured(structured)),
            ),
            _ => (
                TeardownCause::PumpFailure,
                Some(TeardownDetail::Structured(structured)),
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
    match detail {
        Some(TeardownDetail::Structured(s)) => {
            tracing::warn!(
                teardown_cause = ?cause,
                teardown_class = s.class,
                teardown_resource = s.resource.unwrap_or("none"),
                teardown_limit = s.limit,
                item_kind = s.item_kind.unwrap_or("none"),
                summary = s.summary,
                "ACP process driver latched teardown"
            );
        }
        Some(TeardownDetail::Frame(failure)) => {
            tracing::warn!(
                teardown_cause = ?cause,
                teardown_class = "frame",
                teardown_resource = "wire",
                frame_kind = ?failure.kind,
                frame_method = failure
                    .method
                    .as_ref()
                    .map(|tag| tag.as_str())
                    .unwrap_or("none"),
                "ACP process driver latched teardown"
            );
        }
        Some(TeardownDetail::Exit(exit)) => {
            tracing::warn!(
                teardown_cause = ?cause,
                teardown_class = "processExit",
                teardown_resource = "process",
                exit = ?exit,
                "ACP process driver latched teardown"
            );
        }
        None => {
            tracing::warn!(
                teardown_cause = ?cause,
                teardown_class = "unspecified",
                teardown_resource = "none",
                "ACP process driver latched teardown"
            );
        }
    }
}
