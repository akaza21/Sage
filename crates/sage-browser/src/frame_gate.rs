//! Thread-safe frame and tick suppression gate for hidden or unloaded browser tabs (#1439).

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameGateStats {
    pub frozen: bool,
    pub unloaded: bool,
    pub freeze_epoch: u64,
    pub frames_emitted: u64,
    pub frames_suppressed: u64,
    pub ticks_suppressed: u64,
}

#[derive(Debug, Default)]
struct FrameGateInner {
    frozen: AtomicBool,
    unloaded: AtomicBool,
    freeze_epoch: AtomicU64,
    frames_emitted: AtomicU64,
    frames_suppressed: AtomicU64,
    ticks_suppressed: AtomicU64,
}

/// Shared admission gate that stops hidden or unloaded browser workers from emitting
/// screencast frames or running idle ticks once frozen/unloaded.
#[derive(Debug, Clone, Default)]
pub struct TabFrameGate {
    inner: Arc<FrameGateInner>,
}

impl TabFrameGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_frozen(&self) -> bool {
        self.inner.frozen.load(Ordering::Acquire)
    }

    pub fn is_unloaded(&self) -> bool {
        self.inner.unloaded.load(Ordering::Acquire)
    }

    pub fn freeze_epoch(&self) -> u64 {
        self.inner.freeze_epoch.load(Ordering::Acquire)
    }

    /// Toggles hidden/frozen state. Once unloaded, thawing is ignored permanently.
    pub fn set_frozen(&self, frozen: bool) {
        if self.inner.unloaded.load(Ordering::Acquire) {
            self.inner.frozen.store(true, Ordering::Release);
            return;
        }
        let prev = self.inner.frozen.swap(frozen, Ordering::AcqRel);
        if frozen && !prev {
            self.inner.freeze_epoch.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Permanently closes the gate when a tab's worker/view is unloaded.
    pub fn unload(&self) {
        self.inner.unloaded.store(true, Ordering::Release);
        self.inner.frozen.store(true, Ordering::Release);
        self.inner.freeze_epoch.fetch_add(1, Ordering::AcqRel);
    }

    /// Returns `true` only while the tab is awake and not unloaded.
    pub fn admit_frame(&self) -> bool {
        if self.inner.unloaded.load(Ordering::Acquire) || self.inner.frozen.load(Ordering::Acquire)
        {
            self.inner.frames_suppressed.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        self.inner.frames_emitted.fetch_add(1, Ordering::Relaxed);
        true
    }

    /// Returns `true` only while the tab is awake and not unloaded.
    pub fn admit_tick(&self) -> bool {
        if self.inner.unloaded.load(Ordering::Acquire) || self.inner.frozen.load(Ordering::Acquire)
        {
            self.inner.ticks_suppressed.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        true
    }

    pub fn stats(&self) -> FrameGateStats {
        FrameGateStats {
            frozen: self.is_frozen(),
            unloaded: self.is_unloaded(),
            freeze_epoch: self.freeze_epoch(),
            frames_emitted: self.inner.frames_emitted.load(Ordering::Relaxed),
            frames_suppressed: self.inner.frames_suppressed.load(Ordering::Relaxed),
            ticks_suppressed: self.inner.ticks_suppressed.load(Ordering::Relaxed),
        }
    }
}
