//! How Sage ends a harness it no longer needs. A harness may still be saving
//! work when Sage lets it go: Claude Code, for one, refreshes an expiring
//! OAuth sign-in during a turn, and the sign-in server retires the old refresh
//! token as soon as it answers. On a clean exit the harness waits for that
//! refresh and saves the new token; a process killed in between loses it, and
//! the saved sign-in can no longer be refreshed on any machine that shares it.
//! So every intentional close ends the harness's input first, leaves it
//! [`EXIT_GRACE`] to exit on its own, and only then kills it.

use std::{
    process::Child,
    thread,
    time::{Duration, Instant},
};

/// Longer than Claude Code's own wait (about 8.5 s) for an in-flight refresh
/// on exit.
pub const EXIT_GRACE: Duration = Duration::from_secs(10);
pub(super) const EXIT_POLL: Duration = Duration::from_millis(50);

/// The longest an intentional close of a harness may take: the grace it is
/// left to exit on its own, then the explicit-close budget for the kill and
/// the tree to reach zero.
pub fn close_budget() -> Duration {
    EXIT_GRACE + Duration::from_millis(sage_core::limits::LIMITS.deadlines_ms.explicit_close)
}

pub fn close_budget_ms() -> u64 {
    u64::try_from(close_budget().as_millis()).unwrap_or(u64::MAX)
}

/// The grace a harness can still have when its teardown must end by
/// `deadline`: at most [`EXIT_GRACE`], leaving the tree-termination budget to
/// kill whatever is left and reach zero.
pub(super) fn grace_before(deadline: Instant) -> Duration {
    deadline
        .saturating_duration_since(Instant::now())
        .saturating_sub(Duration::from_millis(
            sage_core::limits::LIMITS.deadlines_ms.tree_termination,
        ))
        .min(EXIT_GRACE)
}

/// Waits until `deadline` for `exited` to say that a process whose input Sage
/// has ended is gone. True when it exited on its own.
pub(super) fn exits_by(deadline: Instant, mut exited: impl FnMut() -> bool) -> bool {
    loop {
        if exited() {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        thread::sleep(EXIT_POLL.min(deadline - now));
    }
}

pub(crate) fn exit_or_kill(child: &mut Child, deadline: Instant) -> bool {
    let exited = exits_by(deadline, || !matches!(child.try_wait(), Ok(None)));
    if !exited {
        let _ = child.kill();
        let _ = child.wait();
    }
    exited
}

/// Runs `close` on every item at once, so each harness's grace runs alongside
/// the others' and closing them all takes about as long as the slowest one.
/// Callers pass at most one item per live process tree, which
/// `LIMITS.process.operational_live_trees` bounds. An item whose thread cannot
/// start is closed on the calling thread afterwards.
pub fn close_all<T, R>(items: &[T], close: impl Fn(&T) -> R + Sync) -> Vec<R>
where
    T: Sync,
    R: Send,
{
    thread::scope(|scope| {
        let started: Vec<_> = items
            .iter()
            .map(|item| {
                thread::Builder::new()
                    .name("sage-harness-close".into())
                    .spawn_scoped(scope, || close(item))
            })
            .collect();
        started
            .into_iter()
            .zip(items)
            .map(|(thread, item)| match thread {
                Ok(thread) => thread
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
                Err(_) => close(item),
            })
            .collect()
    })
}

#[cfg(test)]
#[path = "graceful_exit_tests.rs"]
mod tests;
