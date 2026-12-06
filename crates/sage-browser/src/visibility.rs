use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub struct PageVisibility(AtomicBool, AtomicBool, AtomicU64);

impl Default for PageVisibility {
    fn default() -> Self {
        Self(
            AtomicBool::new(false),
            AtomicBool::new(true),
            AtomicU64::new(0),
        )
    }
}

impl PageVisibility {
    pub fn asleep(&self) -> bool {
        self.1.load(Ordering::Acquire)
    }

    pub fn next_generation(&self) -> u64 {
        self.2.fetch_add(1, Ordering::AcqRel).wrapping_add(1)
    }

    pub fn is_current_generation(&self, generation: u64) -> bool {
        self.2.load(Ordering::Acquire) == generation
    }

    pub fn place(&self) -> bool {
        self.next_generation();
        let woke = self.1.swap(false, Ordering::AcqRel);
        self.0.store(true, Ordering::Release);
        woke
    }

    pub fn hide(&self) {
        self.0.store(false, Ordering::Release);
    }

    pub fn sleep(&self) {
        self.1.store(true, Ordering::Release);
    }

    pub fn reveal(&self, show: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
        if self.0.load(Ordering::Acquire) {
            show()
        } else {
            Ok(())
        }
    }
}
