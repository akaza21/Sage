use super::*;
use crate::or_adapter_error::OrAdapterError as _;
pub use sage_core::limits::BATCH_REPLY_EGRESS_BYTES;

impl AdapterBatchBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    fn event_total(&self, event: &AdapterEvent) -> Result<Option<usize>, AdapterRuntimeError> {
        let bytes = event_bytes(event).or_batch_bytes()?;
        Ok(self
            .event_bytes
            .checked_add(bytes)
            .filter(|total| *total <= LIMITS.queues.journal_bytes_per_transaction as usize))
    }

    fn egress_total(&mut self, egress: &AdapterEgress) -> (&mut usize, Option<usize>) {
        let (used, cap) = if egress.token().is_reply() {
            (&mut self.reply_egress_bytes, BATCH_REPLY_EGRESS_BYTES)
        } else {
            (
                &mut self.control_egress_bytes,
                LIMITS.queues.egress_control_bytes_inside_total as usize,
            )
        };
        let total = used.checked_add(egress.frame().wire_len());
        (used, total.filter(|total| *total <= cap))
    }

    fn full_of_events(&self) -> bool {
        self.events.len() >= LIMITS.queues.journal_facts_per_transaction as usize
    }

    fn full_of_egress(&self) -> bool {
        self.egress.len() >= LIMITS.queues.egress_control_frames_inside_total as usize
    }

    pub(crate) fn fits_event(&self, event: &AdapterEvent) -> Result<bool, AdapterRuntimeError> {
        Ok(self.event_total(event)?.is_some() && !self.full_of_events())
    }

    pub(crate) fn fits_egress(&mut self, egress: &AdapterEgress) -> bool {
        self.egress_total(egress).1.is_some() && !self.full_of_egress()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.egress.is_empty()
    }

    pub fn push_event(&mut self, event: AdapterEvent) -> Result<(), AdapterRuntimeError> {
        if self.full_of_events() {
            return Err(AdapterRuntimeError::BatchCount);
        }
        self.event_bytes = self.event_total(&event)?.or_batch_bytes()?;
        self.events.push(event);
        Ok(())
    }

    pub fn push_egress(&mut self, egress: AdapterEgress) -> Result<(), AdapterRuntimeError> {
        if self.full_of_egress() {
            return Err(AdapterRuntimeError::BatchCount);
        }
        let (used, total) = self.egress_total(&egress);
        *used = total.or_batch_bytes()?;
        self.egress.push(egress);
        Ok(())
    }

    pub fn finish(self) -> AdapterBatch {
        AdapterBatch {
            events: self.events,
            egress: self.egress,
            actual_bytes: self.event_bytes + self.control_egress_bytes + self.reply_egress_bytes,
        }
    }
}

impl AdapterBatch {
    pub fn new(
        events: Vec<AdapterEvent>,
        egress: Vec<AdapterEgress>,
    ) -> Result<Self, AdapterRuntimeError> {
        let mut builder = AdapterBatchBuilder::new();
        for event in events {
            builder.push_event(event)?;
        }
        for frame in egress {
            builder.push_egress(frame)?;
        }
        Ok(builder.finish())
    }

    pub fn events(&self) -> &[AdapterEvent] {
        &self.events
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn egress(&self) -> &[AdapterEgress] {
        &self.egress
    }

    pub fn actual_bytes(&self) -> usize {
        self.actual_bytes
    }

    pub fn into_parts(self) -> (Vec<AdapterEvent>, Vec<AdapterEgress>) {
        (self.events, self.egress)
    }
}
