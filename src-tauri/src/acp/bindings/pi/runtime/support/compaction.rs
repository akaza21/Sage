use crate::acp::bindings::adapter::{AdapterEvent, AdapterRuntimeError};
use crate::acp::bindings::pi::protocol::CompactionSummary;
use sage_acp_protocol::{
    intent::{NormalizedPayload, session_event::SessionNoticeLevel},
    lifecycle::ItemLifecycle,
};

use super::super::PiRuntime;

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
        let notice = self.compaction_detail_notice(&summary)?;
        Ok((item, notice))
    }

    pub(super) fn interrupt_compaction(&mut self) -> Result<AdapterEvent, AdapterRuntimeError> {
        self.terminal_compaction(ItemLifecycle::Cancelled)
    }

    pub(super) fn fail_compaction(&mut self) -> Result<AdapterEvent, AdapterRuntimeError> {
        self.terminal_compaction(ItemLifecycle::Failed)
    }

    fn compaction_detail_notice(
        &self,
        summary: &CompactionSummary,
    ) -> Result<Option<AdapterEvent>, AdapterRuntimeError> {
        let header = match summary.reason.as_deref() {
            Some(reason) => format!("Context compacted ({reason})"),
            None if summary.tokens_before.is_some() || summary.estimated_tokens_after.is_some() => {
                "Context compacted".to_owned()
            }
            None => return Ok(None),
        };
        let tokens = match (summary.tokens_before, summary.estimated_tokens_after) {
            (Some(before), Some(after)) => Some(format!("{before} -> ~{after} tokens")),
            (Some(before), None) => Some(format!("{before} tokens before")),
            (None, Some(after)) => Some(format!("~{after} tokens after")),
            (None, None) => None,
        };
        let message = match tokens {
            Some(tokens) => format!("{header}: {tokens}"),
            None => header,
        };
        self.notice(SessionNoticeLevel::Info, "Pi", &message, None)
            .map(Some)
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
