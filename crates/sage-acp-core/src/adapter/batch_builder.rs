use super::*;

pub const BATCH_REPLY_EGRESS_BYTES: usize = LIMITS.wire.frame_bytes as usize + 1;

impl AdapterBatchBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `event` fits in what is left of this batch.
    pub(crate) fn fits_event(&self, event: &AdapterEvent) -> Result<bool, AdapterRuntimeError> {
        let bytes = event_bytes(event).ok_or(AdapterRuntimeError::BatchBytes)?;
        Ok(
            self.events.len() < LIMITS.queues.journal_facts_per_transaction as usize
                && self.event_bytes.checked_add(bytes).is_some_and(|next| {
                    next <= LIMITS.queues.journal_bytes_per_transaction as usize
                }),
        )
    }

    /// Whether `egress` fits in what is left of this batch.
    pub(crate) fn fits_egress(&self, egress: &AdapterEgress) -> bool {
        let frame_bytes = egress.frame().wire_len();
        let (used, cap) = if egress.token().is_reply() {
            (self.reply_egress_bytes, BATCH_REPLY_EGRESS_BYTES)
        } else {
            (
                self.control_egress_bytes,
                LIMITS.queues.egress_control_bytes_inside_total as usize,
            )
        };
        self.egress.len() < LIMITS.queues.egress_control_frames_inside_total as usize
            && used
                .checked_add(frame_bytes)
                .is_some_and(|next| next <= cap)
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.egress.is_empty()
    }

    pub fn push_event(&mut self, event: AdapterEvent) -> Result<(), AdapterRuntimeError> {
        if self.events.len() >= LIMITS.queues.journal_facts_per_transaction as usize {
            return Err(AdapterRuntimeError::BatchCount);
        }
        let next = self
            .event_bytes
            .checked_add(event_bytes(&event).ok_or(AdapterRuntimeError::BatchBytes)?)
            .ok_or(AdapterRuntimeError::BatchBytes)?;
        if next > LIMITS.queues.journal_bytes_per_transaction as usize {
            return Err(AdapterRuntimeError::BatchBytes);
        }
        self.events
            .try_reserve_exact(1)
            .map_err(|_| AdapterRuntimeError::BatchBytes)?;
        self.events.push(event);
        self.event_bytes = next;
        Ok(())
    }

    pub fn push_egress(&mut self, egress: AdapterEgress) -> Result<(), AdapterRuntimeError> {
        if self.egress.len() >= LIMITS.queues.egress_control_frames_inside_total as usize {
            return Err(AdapterRuntimeError::BatchCount);
        }
        let frame_bytes = egress.frame().wire_len();
        let is_reply = egress.token().is_reply();
        let (used, cap) = if is_reply {
            (self.reply_egress_bytes, BATCH_REPLY_EGRESS_BYTES)
        } else {
            (
                self.control_egress_bytes,
                LIMITS.queues.egress_control_bytes_inside_total as usize,
            )
        };
        let next = used
            .checked_add(frame_bytes)
            .ok_or(AdapterRuntimeError::BatchBytes)?;
        if next > cap {
            return Err(AdapterRuntimeError::BatchBytes);
        }
        self.egress
            .try_reserve_exact(1)
            .map_err(|_| AdapterRuntimeError::BatchBytes)?;
        self.egress.push(egress);
        if is_reply {
            self.reply_egress_bytes = next;
        } else {
            self.control_egress_bytes = next;
        }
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
        for value in egress {
            builder.push_egress(value)?;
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
