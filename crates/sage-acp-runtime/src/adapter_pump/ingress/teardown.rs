use sage_acp_core::{
    AdapterRuntimeError, HarnessAdapter, HeldOutput, ResourceMapper, auth_required, remediation,
};
use sage_acp_protocol::lifecycle::{TurnState, TurnTerminalReason};

use super::super::{
    AdapterPump, batch_journal::AdapterBatchJournal, error::AdapterPumpError,
    events::DurableAdapterEvent,
};
use super::shape::IngestMode;
use super::unadmittable::DecodedStep;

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

    pub(super) async fn accept_last_frame(
        &mut self,
        step: DecodedStep,
        now_millis: i64,
    ) -> Result<bool, AdapterPumpError> {
        let ended = matches!(step, DecodedStep::None);
        let accepted = self
            .accept_optional(step, now_millis, IngestMode::Deferred)
            .await?;
        if !ended || accepted {
            return Ok(accepted);
        }
        self.accept_unfinished_replies(now_millis).await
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

    async fn accept_unfinished_replies(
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
            self.accept_batch(batch, now_millis, IngestMode::Deferred)
                .await?;
            accepted = true;
        }
        Ok(accepted)
    }

    pub(super) async fn fail_frame_for_mode<T>(
        &mut self,
        mode: IngestMode,
        failure: sage_acp_core::FrameFailure,
    ) -> Result<T, AdapterPumpError> {
        match mode {
            #[cfg(any(test, feature = "test-support"))]
            IngestMode::Immediate => self.latch_frame(failure),
            IngestMode::Deferred => self.fail_deferred_frame(failure).await,
        }
    }

    pub(super) async fn fail_deferred_frame<T>(
        &mut self,
        failure: sage_acp_core::FrameFailure,
    ) -> Result<T, AdapterPumpError> {
        if !self.pending.is_empty() && self.flush_deferred().await.is_err() {
            self.pending.clear();
            self.teardown = true;
            return Err(AdapterPumpError::TeardownRequired(
                super::super::error::TeardownReason::DeferredFlushFailed,
            ));
        }
        self.pending.clear();
        self.teardown = true;
        Err(AdapterPumpError::Frame(failure))
    }

    pub(super) async fn fail_deferred_mandatory_deny<T>(
        &mut self,
        mode: IngestMode,
    ) -> Result<T, AdapterPumpError> {
        if matches!(mode, IngestMode::Deferred) && !self.pending.is_empty() {
            let _ = self.flush_deferred().await;
        }
        self.pending.clear();
        self.teardown = true;
        Err(AdapterPumpError::Adapter(
            AdapterRuntimeError::MandatoryDenyTeardown,
        ))
    }

    pub(super) async fn fail_deferred_protocol<T>(
        &mut self,
        mode: IngestMode,
        error: AdapterPumpError,
    ) -> Result<T, AdapterPumpError> {
        if matches!(mode, IngestMode::Deferred)
            && !self.pending.is_empty()
            && self.flush_deferred().await.is_err()
        {
            self.pending.clear();
            self.teardown = true;
            return Err(AdapterPumpError::TeardownRequired(
                super::super::error::TeardownReason::DeferredFlushFailed,
            ));
        }
        self.pending.clear();
        self.teardown = true;
        Err(error)
    }

    pub(super) fn fail_capacity<T>(
        &mut self,
        error: AdapterPumpError,
    ) -> Result<T, AdapterPumpError> {
        self.pending.clear();
        self.teardown = true;
        Err(error)
    }
}
