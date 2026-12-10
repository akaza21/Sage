//! Output that did not fit the batch being built, drained in the batches
//! after it.

use std::collections::VecDeque;

use super::*;

/// Bounded maximum number of events + egress frames retained in `HeldOutput`
/// across split batches (well above `items_per_turn + server_requests_per_session`).
pub const MAX_HELD_ITEMS: usize = 4_096;

enum Held {
    Event(Box<AdapterEvent>),
    Egress(AdapterEgress),
}

/// Output held back, in order, once a batch filled up, such as the replies a
/// turn's end shows whole or a burst of permission denies exceeding the 8-frame
/// per-batch control egress cap. Once anything is held, everything after it is
/// held too, so ordering (including terminal turn events) is preserved.
#[derive(Default)]
pub struct HeldOutput(VecDeque<Held>);

impl HeldOutput {
    /// Every one of `events`, to drain from the first batch on.
    pub fn of(events: impl IntoIterator<Item = AdapterEvent>) -> Self {
        Self(
            events
                .into_iter()
                .take(MAX_HELD_ITEMS)
                .map(|event| Held::Event(Box::new(event)))
                .collect(),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Pushes `event` into `batch`, or holds it if anything is already held
    /// or `batch` is full.
    pub fn push_event(
        &mut self,
        batch: &mut AdapterBatchBuilder,
        event: AdapterEvent,
    ) -> Result<(), AdapterRuntimeError> {
        if self.0.is_empty() && batch.fits_event(&event)? {
            return batch.push_event(event);
        }
        self.hold(Held::Event(Box::new(event)))
    }

    /// Pushes `egress` into `batch`, or holds it after what is held.
    pub fn push_egress(
        &mut self,
        batch: &mut AdapterBatchBuilder,
        egress: AdapterEgress,
    ) -> Result<(), AdapterRuntimeError> {
        if self.0.is_empty() && batch.fits_egress(&egress) {
            return batch.push_egress(egress);
        }
        self.hold(Held::Egress(egress))
    }

    /// Pushes every event in order, holding any overflow past the current
    /// batch's count or byte budget.
    pub fn push_all_events(
        &mut self,
        batch: &mut AdapterBatchBuilder,
        events: impl IntoIterator<Item = AdapterEvent>,
    ) -> Result<(), AdapterRuntimeError> {
        for event in events {
            self.push_event(batch, event)?;
        }
        Ok(())
    }

    /// Pushes every egress frame in order, holding any overflow past the
    /// current batch's per-lane count or byte budget (for example > 8
    /// permission denies during turn decline).
    pub fn push_all_egress(
        &mut self,
        batch: &mut AdapterBatchBuilder,
        egress: impl IntoIterator<Item = AdapterEgress>,
    ) -> Result<(), AdapterRuntimeError> {
        for frame in egress {
            self.push_egress(batch, frame)?;
        }
        Ok(())
    }

    /// Splits `events` and `egress` into a first valid [`AdapterBatch`],
    /// retaining any remainder inside `self` in strict FIFO order for
    /// subsequent `next_batch()` drains.
    pub fn split_batch(
        &mut self,
        events: impl IntoIterator<Item = AdapterEvent>,
        egress: impl IntoIterator<Item = AdapterEgress>,
    ) -> Result<AdapterBatch, AdapterRuntimeError> {
        let mut batch = AdapterBatchBuilder::new();
        self.push_all_events(&mut batch, events)?;
        self.push_all_egress(&mut batch, egress)?;
        if batch.is_empty() && !self.0.is_empty() {
            return Ok(self.next_batch()?.unwrap_or_else(|| batch.finish()));
        }
        Ok(batch.finish())
    }

    /// The next batch of what is held, as much as fits, or `None` once
    /// everything is drained.
    pub fn next_batch(&mut self) -> Result<Option<AdapterBatch>, AdapterRuntimeError> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let mut batch = AdapterBatchBuilder::new();
        while let Some(held) = self.0.front() {
            let fits = match held {
                Held::Event(event) => batch.fits_event(event)?,
                Held::Egress(egress) => batch.fits_egress(egress),
            };
            if !fits {
                break;
            }
            match self.0.pop_front() {
                Some(Held::Event(event)) => batch.push_event(*event)?,
                Some(Held::Egress(egress)) => batch.push_egress(egress)?,
                None => break,
            }
        }
        if batch.is_empty() {
            return Err(AdapterRuntimeError::BatchBytes);
        }
        Ok(Some(batch.finish()))
    }

    fn hold(&mut self, held: Held) -> Result<(), AdapterRuntimeError> {
        if self.0.len() >= MAX_HELD_ITEMS {
            return Err(AdapterRuntimeError::BatchCount);
        }
        self.0
            .try_reserve(1)
            .map_err(|_| AdapterRuntimeError::BatchBytes)?;
        self.0.push_back(held);
        Ok(())
    }
}
