use std::time::Instant;

use super::{ConfigChannel, ConfigMutation, RuntimeOwner, SessionConfig, SessionConfigOverlay};

/// Where a session is in reading what it offers (a catalogue its options
/// come from).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Hydration {
    Done,
    Reading,
    /// It was still reading when a wait for it ran out. A reply that never
    /// comes then holds nothing back for the rest of the runtime.
    Lapsed,
}

impl ConfigChannel {
    /// Whether the session of the runtime `owner` names is still reading
    /// what it offers. Its stored choices are not restored until it has, or
    /// until a wait for it has run out.
    pub(crate) fn set_hydrating(&self, owner: &RuntimeOwner, hydrating: bool) {
        let mut state = self.lock();
        let Some(entry) = state.entry.as_mut().filter(|e| &e.owner == owner) else {
            return;
        };
        let next = match (entry.hydration, hydrating) {
            (Hydration::Lapsed, _) => Hydration::Lapsed,
            (_, true) => Hydration::Reading,
            (_, false) => Hydration::Done,
        };
        if entry.hydration != next {
            entry.hydration = next;
            drop(state);
            self.changed.notify_all();
        }
    }
    /// Hands out, exactly once, the live overlay of a runtime whose stored
    /// choices have not been reapplied, with whether it started a new
    /// session. It stays pending while the session is hydrating and until
    /// `ready` accepts what it reports, so a harness that reports its
    /// options after activation is restored before its next prompt instead.
    /// `held` are the stored choices it is about to reapply; see `release`.
    pub fn take_restore(
        &self,
        owner: &RuntimeOwner,
        held: &[ConfigMutation],
        ready: impl FnOnce(&SessionConfig) -> bool,
    ) -> Option<(SessionConfigOverlay, bool)> {
        let mut state = self.lock();
        let entry = state.entry.as_mut().filter(|e| {
            e.live && e.restore_pending && e.hydration != Hydration::Reading && &e.owner == owner
        })?;
        let overlay = entry.overlay.as_ref().filter(|o| ready(&o.config))?.clone();
        entry.restore_pending = false;
        entry.restoring = true;
        entry.held = held.to_vec();
        Some((overlay, entry.new_session))
    }
    /// Waits, until `deadline`, while the runtime `owner` names has a
    /// restore pending and its session is still reading the options it
    /// needs, so a prompt sent right after activation does not go out ahead
    /// of them; the caller waits only when it has stored choices to restore.
    /// Returns at once otherwise. A session still reading at `deadline` has
    /// lapsed, and no restore waits for it again.
    pub fn wait_while_hydrating(&self, owner: &RuntimeOwner, deadline: Instant) {
        let mut state = self.lock();
        loop {
            let Some(entry) = state.entry.as_mut().filter(|e| {
                e.live
                    && e.restore_pending
                    && e.hydration == Hydration::Reading
                    && &e.owner == owner
            }) else {
                return;
            };
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                entry.hydration = Hydration::Lapsed;
                return;
            };
            state = self
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
        }
    }
}
