use std::{
    sync::OnceLock,
    time::{Duration, Instant},
};

/// The moment `after` from now on the clock that orders every bounded queue.
pub(crate) fn monotonic_deadline_millis(after: Duration) -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let elapsed = ORIGIN.get_or_init(Instant::now).elapsed().as_millis();
    elapsed
        .saturating_add(after.as_millis())
        .min(u128::from(u64::MAX)) as u64
}
