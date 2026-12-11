use std::time::{Duration, Instant};

use super::BrowserFailure;

pub const HAND_BACK_WAIT: Duration = Duration::from_secs(300);
pub const POLL: Duration = Duration::from_millis(100);

pub struct PauseSignals<Holds, Generation, Current> {
    pub user_holds: Holds,
    pub hand_backs: Generation,
    pub owner_current: Current,
}

pub fn paused<T>(outcome: &Result<T, BrowserFailure>, declined_by_take_over: bool) -> bool {
    match outcome {
        Err(BrowserFailure::UserControl) => true,
        Err(BrowserFailure::Denied) => declined_by_take_over,
        _ => false,
    }
}

pub fn run_with_pause<T, Holds, Generation, Current>(
    mut attempt: impl FnMut() -> Result<T, BrowserFailure>,
    is_paused: impl FnOnce(&Result<T, BrowserFailure>) -> bool,
    signals: PauseSignals<Holds, Generation, Current>,
    wait: Duration,
    poll: Duration,
) -> Result<T, BrowserFailure>
where
    Holds: Fn() -> bool,
    Generation: Fn() -> u64,
    Current: Fn() -> bool,
{
    let generation = (signals.hand_backs)();
    let first = attempt();
    if !is_paused(&first) || !(signals.owner_current)() {
        return first;
    }
    let deadline = Instant::now() + wait;
    loop {
        if !(signals.owner_current)() {
            return Err(BrowserFailure::UserControl);
        }
        if !(signals.user_holds)() {
            if (signals.hand_backs)() != generation {
                return attempt();
            }
            return match first {
                Err(BrowserFailure::UserControl) => Err(BrowserFailure::Denied),
                other => other,
            };
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(BrowserFailure::UserControl);
        }
        std::thread::sleep(poll.min(left));
    }
}
