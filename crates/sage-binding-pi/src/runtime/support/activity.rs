use sage_acp_core::{AdapterEvent, AdapterRuntimeError, OrAdapterError};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::{
        ExternalId, NormalizedPayload,
        session_event::{SessionActivity, SessionActivityState, SessionScopedEvent},
    },
    lifecycle::{ItemLifecycle, TurnState},
};

use super::{super::PiRuntime, replies::ended};

const RETRY_PREFIX: &str = "retry:";

impl PiRuntime {
    pub(super) fn start_compaction(&mut self) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = self.next_local_item("compaction")?;
        self.active_turn.as_mut().or_operation()?.compaction_id = Some(id.clone());
        let notice = NormalizedPayload::CompactionNotice;
        self.item(id, ItemLifecycle::Started, None, notice)
    }

    pub(super) fn end_compaction(
        &mut self,
        outcome: TurnState,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let turn = self.active_turn.as_mut().or_operation()?;
        let id = turn.compaction_id.take().or_operation()?;
        self.item(
            id,
            ended(outcome),
            None,
            NormalizedPayload::CompactionNotice,
        )
    }

    pub(super) fn compacted(&self, progress: String) -> Result<AdapterEvent, AdapterRuntimeError> {
        self.activity(
            "pi-compaction".to_owned(),
            ("compaction", "Context compacted"),
            SessionActivityState::Completed,
            Some(progress),
        )
    }

    pub(super) fn retry_activity(
        &self,
        attempt: u64,
        max_attempts: Option<u64>,
        state: SessionActivityState,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let Some(turn) = self.active_turn.as_ref() else {
            return Ok(AdapterEvent::IgnoredLate);
        };
        let progress = match (state, max_attempts) {
            (SessionActivityState::Running, Some(maximum)) => {
                Some(format!("Attempt {attempt} of {maximum} failed; retrying"))
            }
            (SessionActivityState::Running, None) => {
                Some(format!("Attempt {attempt} failed; retrying"))
            }
            (SessionActivityState::Completed, _) => {
                Some(format!("Retried after attempt {attempt}"))
            }
            _ => None,
        };
        self.activity(
            format!("{RETRY_PREFIX}{}", turn.external_id.as_str()),
            ("retry", "Retry after an error"),
            state,
            progress,
        )
    }

    fn activity(
        &self,
        id: String,
        (kind, label): (&str, &str),
        state: SessionActivityState,
        progress: Option<String>,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let activity = SessionActivity {
            id: ExternalId::new("activityId", id).or_frame()?,
            kind: RequiredText::new("activityKind", kind).or_frame()?,
            label: RequiredText::new("activityLabel", label).or_frame()?,
            state,
            progress: progress
                .map(|progress| RequiredText::new("activityProgress", progress))
                .transpose()
                .or_frame()?,
            command_line: None,
            stoppable: state == SessionActivityState::Running,
            in_previous_turn: false,
        };
        Ok(self.session_event(SessionScopedEvent::Activity(activity)))
    }

    pub(super) fn is_current_retry(&self, activity: &ExternalId) -> bool {
        self.translator.waiting_to_retry()
            && activity
                .as_str()
                .strip_prefix(RETRY_PREFIX)
                .zip(self.active_turn.as_ref())
                .is_some_and(|(turn, active)| turn == active.external_id.as_str())
    }
}
