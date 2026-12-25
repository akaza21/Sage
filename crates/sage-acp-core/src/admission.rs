use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Debug)]
pub struct Admission<B, E> {
    state: Mutex<Result<Arc<B>, E>>,
    drift: E,
}

impl<B, E: Copy> Admission<B, E> {
    pub fn new(start: Result<Arc<B>, E>, drift: E) -> Self {
        Self {
            state: Mutex::new(start),
            drift,
        }
    }

    pub fn set(&self, next: Result<Arc<B>, E>) {
        *self.lock() = next;
    }

    pub fn current(&self) -> Result<Arc<B>, E> {
        self.lock().clone()
    }

    pub fn is_available(&self) -> bool {
        self.lock().is_ok()
    }

    pub fn unavailable(&self) -> Option<E> {
        self.lock().as_ref().err().copied()
    }

    pub fn update(
        &self,
        decide: impl FnOnce(&Result<Arc<B>, E>) -> Option<Result<Arc<B>, E>>,
    ) -> Result<Arc<B>, E> {
        let mut state = self.lock();
        if let Some(next) = decide(&state) {
            *state = next;
        }
        state.clone()
    }

    pub fn replace(&self, seen: &Arc<B>, next: Result<Arc<B>, E>) -> Result<Arc<B>, E> {
        self.update(|state| {
            state
                .as_ref()
                .is_ok_and(|current| Arc::ptr_eq(current, seen))
                .then_some(next)
        })
    }

    pub fn recheck(&self, valid: impl FnOnce(&B) -> bool) -> Result<Arc<B>, E> {
        let seen = self.current()?;
        let next = if valid(&seen) {
            Ok(Arc::clone(&seen))
        } else {
            Err(self.drift)
        };
        let current = self.replace(&seen, next)?;
        Arc::ptr_eq(&current, &seen)
            .then_some(current)
            .ok_or(self.drift)
    }

    fn lock(&self) -> MutexGuard<'_, Result<Arc<B>, E>> {
        self.state.lock().unwrap_or_else(|poisoned| {
            let mut state = poisoned.into_inner();
            *state = Err(self.drift);
            state
        })
    }
}
