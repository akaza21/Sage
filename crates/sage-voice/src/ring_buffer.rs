//! Lock-free bounded SPSC ring buffer for real-time microphone audio capture.

use std::cell::UnsafeCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// Hard capacity: 30 seconds at 16 kHz mono f32 (~1.92 MiB).
pub(crate) const MAX_AUDIO_RING_SAMPLES: usize = 16_000 * 30;

struct RingInner {
    capacity: usize,
    buffer: Box<[UnsafeCell<f32>]>,
    write_pos: AtomicUsize,
    read_pos: AtomicUsize,
    dropped_samples: AtomicU64,
}

// SAFETY: Access to `buffer` slots is strictly partitioned between the single
// producer (`AudioRingProducer`) and single consumer (`AudioRingConsumer`) via
// acquire/release atomic indices `write_pos` and `read_pos`.
unsafe impl Sync for RingInner {}

pub(crate) struct AudioRingProducer {
    inner: Arc<RingInner>,
}

pub(crate) struct AudioRingConsumer {
    inner: Arc<RingInner>,
}

pub(crate) fn audio_ring(capacity: usize) -> (AudioRingProducer, AudioRingConsumer) {
    let capacity = capacity.clamp(256, MAX_AUDIO_RING_SAMPLES);
    // Allocate capacity + 1 slots so full vs empty is unambiguous without masking.
    let slots = capacity + 1;
    let mut vec = Vec::with_capacity(slots);
    for _ in 0..slots {
        vec.push(UnsafeCell::new(0.0f32));
    }
    let inner = Arc::new(RingInner {
        capacity: slots,
        buffer: vec.into_boxed_slice(),
        write_pos: AtomicUsize::new(0),
        read_pos: AtomicUsize::new(0),
        dropped_samples: AtomicU64::new(0),
    });
    (
        AudioRingProducer {
            inner: Arc::clone(&inner),
        },
        AudioRingConsumer { inner },
    )
}

impl AudioRingProducer {
    /// Non-blocking, non-allocating push from the real-time audio callback.
    /// Drops tail samples rather than blocking if the consumer is stalled.
    pub(crate) fn push_slice(&self, samples: &[f32]) -> usize {
        let cap = self.inner.capacity;
        let mut write = self.inner.write_pos.load(Ordering::Relaxed);
        let read = self.inner.read_pos.load(Ordering::Acquire);
        let available = if read > write {
            read - write - 1
        } else {
            cap - (write - read) - 1
        };
        let to_write = samples.len().min(available);
        for &sample in &samples[..to_write] {
            // SAFETY: Single producer exclusively owns slots between `write` and `read - 1`.
            unsafe {
                *self.inner.buffer[write].get() = sample;
            }
            write += 1;
            if write == cap {
                write = 0;
            }
        }
        if to_write > 0 {
            self.inner.write_pos.store(write, Ordering::Release);
        }
        let dropped = samples.len() - to_write;
        if dropped > 0 {
            self.inner
                .dropped_samples
                .fetch_add(dropped as u64, Ordering::Relaxed);
        }
        to_write
    }
}

impl AudioRingConsumer {
    /// Drains up to `out.len()` available samples into `out`.
    pub(crate) fn pop_slice(&self, out: &mut [f32]) -> usize {
        let cap = self.inner.capacity;
        let mut read = self.inner.read_pos.load(Ordering::Relaxed);
        let write = self.inner.write_pos.load(Ordering::Acquire);
        let available = if write >= read {
            write - read
        } else {
            cap - (read - write)
        };
        let to_read = out.len().min(available);
        for slot in &mut out[..to_read] {
            // SAFETY: Single consumer exclusively reads slots published before `write`.
            *slot = unsafe { *self.inner.buffer[read].get() };
            read += 1;
            if read == cap {
                read = 0;
            }
        }
        if to_read > 0 {
            self.inner.read_pos.store(read, Ordering::Release);
        }
        to_read
    }

    #[cfg(test)]
    pub(crate) fn dropped_samples(&self) -> u64 {
        self.inner.dropped_samples.load(Ordering::Relaxed)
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
        assert_eq!(rx.dropped_samples(), 44);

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
