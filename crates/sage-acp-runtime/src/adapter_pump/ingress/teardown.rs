use sage_acp_core::{HarnessAdapter, HeldOutput, ResourceMapper, auth_required, remediation};
use sage_acp_protocol::lifecycle::{TurnState, TurnTerminalReason};

use super::super::{
    AdapterPump,
    batch_journal::AdapterBatchJournal,
    error::{AdapterPumpError, TeardownReason},
    events::DurableAdapterEvent,
};

impl<A: HarnessAdapter, J: AdapterBatchJournal, R: ResourceMapper> AdapterPump<A, J, R> {
    pub(super) async fn fail_turn_for_sign_in(
        &mut self,
        now_millis: i64,
        source_bytes: usize,
    ) -> Result<(), AdapterPumpError> {
        let (message, remediation) = self.sign_in_detail();
        self.terminalize_active_turn(
            TurnTerminalReason::AuthRequired,
            message,
            remediation,
            now_millis,
            source_bytes,
        )
        .await
    }

    pub(crate) async fn fail_unwritten_prompt_for_sign_in(
        &mut self,
        now_millis: i64,
    ) -> Result<(), AdapterPumpError> {
        let (message, remediation) = self.sign_in_detail();
        let measured = [message, remediation]
            .into_iter()
            .flatten()
            .map(|text| text.len())
            .sum::<usize>();
        self.fail_turn_for_sign_in(now_millis, measured.max(1))
            .await
    }

    fn sign_in_detail(&self) -> (Option<String>, Option<String>) {
        let Some(detail) = self.adapter.refusal_detail() else {
            return (None, None);
        };
        (
            auth_required(detail.message()),
            remediation(detail.remediation()),
        )
    }

    async fn terminalize_active_turn(
        &mut self,
        reason: TurnTerminalReason,
        message: Option<String>,
        remediation: Option<String>,
        now_millis: i64,
        source_bytes: usize,
    ) -> Result<(), AdapterPumpError> {
        if self.terminal.is_some() {
            return Ok(());
        }
        self.commit_and_egress(
            vec![
                DurableAdapterEvent::Turn {
                    native_turn_id: None,
                    scope: self.scope(),
                    state: TurnState::Failed,
                    now_millis,
                },
                DurableAdapterEvent::TerminalReason {
                    scope: self.scope(),
                    reason,
                    message,
                    remediation,
                    resets_at_ms: None,
                    now_millis,
                },
            ],
            source_bytes,
            Vec::new(),
        )
        .await
    }

    pub(crate) async fn commit_unfinished_replies(
        &mut self,
        now_millis: i64,
    ) -> Result<(), AdapterPumpError> {
        if self.accept_unfinished_replies(now_millis).await? {
            self.flush_deferred().await?;
        }
        Ok(())
    }

    pub(super) async fn accept_unfinished_replies(
        &mut self,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        if self.terminal.is_some() || self.ensure_live().is_err() {
            return Ok(false);
        }
        let Ok(events) = self.adapter.unfinished_replies() else {
            return Ok(false);
        };
        let mut replies = HeldOutput::of(events);
        let mut accepted = false;
        while let Some(batch) = replies.next_batch()? {
            self.accept_batch(batch, now_millis).await?;
            accepted = true;
        }
        Ok(accepted)
    }

    pub(super) async fn flush_pending(&mut self) -> Result<(), AdapterPumpError> {
        if !self.pending.is_empty() {
            self.flush_deferred().await?;
        }
        Ok(())
    }

    /// Saves what was read before the fault, then stops the pump.
    pub(super) async fn fail_deferred(
        &mut self,
        error: impl Into<AdapterPumpError>,
    ) -> AdapterPumpError {
        match self.flush_pending().await {
            Ok(()) => self.fail(error),
            Err(_) => self.tear_down(TeardownReason::DeferredFlushFailed),
        }
    }
}
