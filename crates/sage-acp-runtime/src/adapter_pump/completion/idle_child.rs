use sage_core::limits::LIMITS;

use crate::TurnNotice;
use crate::adapter_pump::{coalescer::prepare_child_replacement, events::DurableAdapterEvent};

#[derive(Default)]
pub(super) struct PendingIdleChildBatch {
    events: Vec<DurableAdapterEvent>,
    event_bytes: Vec<usize>,
    payload_bytes: usize,
    actual_bytes: usize,
    has_possible_notice: bool,
}

impl PendingIdleChildBatch {
    fn replaceable_index(&self, event: &DurableAdapterEvent) -> Option<usize> {
        let DurableAdapterEvent::ChildLiveItem {
            child_thread_id,
            child_turn_id,
            item_id,
            ..
        } = event
        else {
            return None;
        };
        self.events
            .iter()
            .enumerate()
            .rev()
            .take_while(|(_, queued)| {
                !matches!(
                    queued,
                    DurableAdapterEvent::ChildTurnStatus {
                        child_thread_id: barrier,
                        ..
                    } if barrier == child_thread_id
                )
            })
            .find(|(_, queued)| {
                matches!(
                    queued,
                    DurableAdapterEvent::ChildLiveItem {
                        child_thread_id: c_thread,
                        child_turn_id: c_turn,
                        item_id: c_item,
                        ..
                    } if c_thread == child_thread_id
                        && c_turn == child_turn_id
                        && c_item == item_id
                )
            })
            .map(|(index, _)| index)
    }

    pub(super) fn would_exceed(
        &self,
        event: &DurableAdapterEvent,
        payload_bytes: usize,
        frame_bytes: usize,
    ) -> bool {
        if self.events.is_empty() {
            return false;
        }
        let max_facts = LIMITS.queues.journal_facts_per_transaction as usize;
        let max_bytes = LIMITS.queues.journal_bytes_per_transaction as usize;
        let (next_count, next_payload) = if let Some(index) = self.replaceable_index(event) {
            (
                self.events.len(),
                self.payload_bytes
                    .saturating_sub(self.event_bytes[index])
                    .saturating_add(payload_bytes),
            )
        } else {
            (
                self.events.len().saturating_add(1),
                self.payload_bytes.saturating_add(payload_bytes),
            )
        };
        next_count > max_facts
            || next_payload > max_bytes
            || self.actual_bytes.saturating_add(frame_bytes) > max_bytes
    }

    pub(super) fn push(
        &mut self,
        mut event: DurableAdapterEvent,
        payload_bytes: usize,
        frame_bytes: usize,
        notice: TurnNotice,
    ) {
        if matches!(notice, TurnNotice::Possible) {
            self.has_possible_notice = true;
        }
        self.actual_bytes = self.actual_bytes.saturating_add(frame_bytes);
        if let Some(index) = self.replaceable_index(&event) {
            if !prepare_child_replacement(&mut self.events[index], &mut event) {
                return;
            }
            self.payload_bytes = self
                .payload_bytes
                .saturating_sub(self.event_bytes[index])
                .saturating_add(payload_bytes);
            self.event_bytes[index] = payload_bytes;
            self.events[index] = event;
            return;
        }
        self.payload_bytes = self.payload_bytes.saturating_add(payload_bytes);
        self.event_bytes.push(payload_bytes);
        self.events.push(event);
    }

    pub(super) fn take(&mut self) -> Option<(Vec<DurableAdapterEvent>, usize, TurnNotice)> {
        if self.events.is_empty() {
            return None;
        }
        let events = std::mem::take(&mut self.events);
        self.event_bytes.clear();
        self.payload_bytes = 0;
        let actual_bytes = std::mem::take(&mut self.actual_bytes);
        let notice = if std::mem::take(&mut self.has_possible_notice) {
            TurnNotice::Possible
        } else {
            TurnNotice::None
        };
        Some((events, actual_bytes, notice))
    }
}
