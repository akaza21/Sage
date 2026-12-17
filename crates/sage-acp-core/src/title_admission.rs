use std::sync::{Arc, Mutex};

#[derive(Default)]
pub struct TitleAdmission {
    state: Mutex<State>,
}
#[derive(Default)]
struct State {
    busy: bool,
    foreground: u64,
    active_turns: usize,
}
impl TitleAdmission {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    pub fn foreground(&self) {
        self.state().foreground += 1;
    }
    pub fn turn(self: &Arc<Self>) -> ForegroundLease {
        let mut state = self.state();
        state.foreground += 1;
        state.active_turns += 1;
        ForegroundLease(Arc::clone(self))
    }
    pub fn generation(&self) -> u64 {
        self.state().foreground
    }
    /// Cheap, transaction-free check that a completed-turn title could be
    /// admitted now: no title holds the lease and no foreground turn runs.
    pub fn admits(&self) -> bool {
        let state = self.state();
        !state.busy && state.active_turns == 0
    }
    pub fn acquire(self: &Arc<Self>) -> Option<(Lease, u64)> {
        self.acquire_with_active_turns(false)
    }
    pub fn acquire_parallel(self: &Arc<Self>) -> Option<(Lease, u64)> {
        self.acquire_with_active_turns(true)
    }
    fn acquire_with_active_turns(
        self: &Arc<Self>,
        allow_active_turns: bool,
    ) -> Option<(Lease, u64)> {
        let mut state = self.state();
        if state.busy || (!allow_active_turns && state.active_turns != 0) {
            return None;
        }
        state.busy = true;
        Some((Lease(Arc::clone(self)), state.foreground))
    }
}

pub struct ForegroundLease(Arc<TitleAdmission>);
impl Drop for ForegroundLease {
    fn drop(&mut self) {
        self.0.state().active_turns -= 1;
    }
}
pub struct Lease(Arc<TitleAdmission>);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.state().busy = false;
    }
}
