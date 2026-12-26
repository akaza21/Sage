//! Lock-free bounded SPSC ring buffer for real-time microphone audio capture.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

/// Hard capacity: 30 seconds at 16 kHz mono f32 (~1.92 MiB).
pub(crate) const MAX_AUDIO_RING_SAMPLES: usize = 16_000 * 30;

struct RingInner {
    slots: Box<[AtomicU32]>,
    written: AtomicUsize,
    read: AtomicUsize,
}

impl RingInner {
    fn slots_from(&self, position: usize) -> impl Iterator<Item = &AtomicU32> {
        let (before, after) = self.slots.split_at(position % self.slots.len());
        after.iter().chain(before)
    }
}

pub(crate) struct AudioRingProducer(Arc<RingInner>);

pub(crate) struct AudioRingConsumer(Arc<RingInner>);

pub(crate) fn audio_ring(capacity: usize) -> (AudioRingProducer, AudioRingConsumer) {
    let capacity = capacity.clamp(256, MAX_AUDIO_RING_SAMPLES);
    let inner = Arc::new(RingInner {
        slots: (0..capacity).map(|_| AtomicU32::new(0)).collect(),
        written: AtomicUsize::new(0),
        read: AtomicUsize::new(0),
    });
    (
        AudioRingProducer(Arc::clone(&inner)),
        AudioRingConsumer(inner),
    )
}

impl AudioRingProducer {
    /// Non-blocking, non-allocating push from the real-time audio callback.
    /// Drops tail samples rather than blocking if the consumer is stalled.
    pub(crate) fn push_slice(&self, samples: &[f32]) -> usize {
        let ring = &self.0;
        let written = ring.written.load(Ordering::Relaxed);
        let queued = written - ring.read.load(Ordering::Acquire);
        let count = samples.len().min(ring.slots.len() - queued);
        for (slot, sample) in ring.slots_from(written).zip(&samples[..count]) {
            slot.store(sample.to_bits(), Ordering::Relaxed);
        }
        ring.written.store(written + count, Ordering::Release);
        count
    }
}

impl AudioRingConsumer {
    /// Drains up to `out.len()` available samples into `out`.
    pub(crate) fn pop_slice(&self, out: &mut [f32]) -> usize {
        let ring = &self.0;
        let read = ring.read.load(Ordering::Relaxed);
        let queued = ring.written.load(Ordering::Acquire) - read;
        let count = out.len().min(queued);
        for (slot, sample) in ring.slots_from(read).zip(&mut out[..count]) {
            *sample = f32::from_bits(slot.load(Ordering::Relaxed));
        }
        ring.read.store(read + count, Ordering::Release);
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_preserves_order_and_bounds_overflow() {
        let (tx, rx) = audio_ring(256);
        let input: Vec<f32> = (0..300).map(|i| i as f32).collect();
        let written = tx.push_slice(&input);
        assert_eq!(written, 256);

        let mut out = vec![0.0f32; 100];
        assert_eq!(rx.pop_slice(&mut out), 100);
        assert_eq!(out[0], 0.0);
        assert_eq!(out[99], 99.0);

        // Wrap around write
        let tail: Vec<f32> = (1000..1080).map(|i| i as f32).collect();
        assert_eq!(tx.push_slice(&tail), 80);

        let mut rest = vec![0.0f32; 300];
        let read = rx.pop_slice(&mut rest);
        assert_eq!(read, 156 + 80);
        assert_eq!(rest[0], 100.0);
        assert_eq!(rest[155], 255.0);
        assert_eq!(rest[156], 1000.0);
        assert_eq!(rest[235], 1079.0);
    }
}
