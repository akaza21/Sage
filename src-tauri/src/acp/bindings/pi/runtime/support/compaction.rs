use crate::acp::bindings::adapter::{AdapterEvent, AdapterRuntimeError};
use crate::acp::bindings::pi::protocol::CompactionSummary;
use crate::acp::redaction::text::{clip_display, neutralized};
use sage_acp_protocol::{
    contract::RequiredText,
    intent::{
        ExternalId, NormalizedPayload,
        session_event::{
            SESSION_ACTIVITY_LABEL_BYTES, SESSION_ACTIVITY_PROGRESS_BYTES, SessionActivity,
            SessionActivityState, SessionScopedEvent,
        },
    },
    lifecycle::ItemLifecycle,
};

use super::super::PiRuntime;

const PI_COMPACTION_ACTIVITY: &str = "pi-compaction";

impl PiRuntime {
    pub(super) fn start_compaction(&mut self) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = self.next_local_item("compaction")?;
        self.active_turn
            .as_mut()
            .ok_or(AdapterRuntimeError::Operation)?
            .compaction_id = Some(id.clone());
        self.item(
            id,
            ItemLifecycle::Started,
            None,
            NormalizedPayload::CompactionNotice,
        )
    }

    pub(super) fn finish_compaction(
        &mut self,
        summary: CompactionSummary,
    ) -> Result<(AdapterEvent, Option<AdapterEvent>), AdapterRuntimeError> {
        let item = self.terminal_compaction(ItemLifecycle::Completed)?;
        let activity = self.compaction_activity(&summary)?;
        Ok((item, activity))
    }

    pub(super) fn interrupt_compaction(&mut self) -> Result<AdapterEvent, AdapterRuntimeError> {
        self.terminal_compaction(ItemLifecycle::Cancelled)
    }

    pub(super) fn fail_compaction(&mut self) -> Result<AdapterEvent, AdapterRuntimeError> {
        self.terminal_compaction(ItemLifecycle::Failed)
    }

    fn compaction_activity(
        &self,
        summary: &CompactionSummary,
    ) -> Result<Option<AdapterEvent>, AdapterRuntimeError> {
        let tokens = match (summary.tokens_before, summary.estimated_tokens_after) {
            (Some(before), Some(after)) => Some(format!("{before} \u{2192} ~{after} tokens")),
            (Some(before), None) => Some(format!("{before} tokens before")),
            (None, Some(after)) => Some(format!("~{after} tokens after")),
            (None, None) => None,
        };
        let progress = match (tokens, summary.reason.as_deref()) {
            (Some(t), Some(reason)) => Some(format!("{t} ({reason})")),
            (Some(t), None) => Some(t),
            (None, Some(reason)) => Some(reason.to_owned()),
            (None, None) => return Ok(None),
        };
        let label = clip_display("Context compacted", SESSION_ACTIVITY_LABEL_BYTES);
        let progress = progress
            .map(|text| clip_display(&neutralized(&text, true), SESSION_ACTIVITY_PROGRESS_BYTES))
            .filter(|text| !text.is_empty())
            .map(|text| RequiredText::new("activityProgress", text))
            .transpose()
            .map_err(|_| AdapterRuntimeError::Frame)?;
        let activity = SessionActivity {
            id: ExternalId::new("activityId", PI_COMPACTION_ACTIVITY)
                .map_err(|_| AdapterRuntimeError::Frame)?,
            kind: RequiredText::new("activityKind", "compaction")
                .map_err(|_| AdapterRuntimeError::Frame)?,
            label: RequiredText::new("activityLabel", label)
                .map_err(|_| AdapterRuntimeError::Frame)?,
            state: SessionActivityState::Completed,
            progress,
            stoppable: false,
            in_previous_turn: false,
        };
        Ok(Some(
            self.session_event(SessionScopedEvent::Activity(activity)),
        ))
    }

    fn terminal_compaction(
        &mut self,
        lifecycle: ItemLifecycle,
    ) -> Result<AdapterEvent, AdapterRuntimeError> {
        let id = self
            .active_turn
            .as_mut()
            .and_then(|turn| turn.compaction_id.take())
            .ok_or(AdapterRuntimeError::Operation)?;
        self.item(id, lifecycle, None, NormalizedPayload::CompactionNotice)
    }
}
