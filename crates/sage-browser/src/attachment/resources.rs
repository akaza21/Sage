use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicU64, Ordering},
};

use super::{AttachmentLease, BrowserAttachments, LeaseState};
use crate::error::AttachmentError;

#[derive(Clone)]
pub struct DiagnosticScope {
    lease: Weak<LeaseState>,
    resources: Weak<Resources>,
    lane: u64,
    wake: u64,
}

impl PartialEq for DiagnosticScope {
    fn eq(&self, other: &Self) -> bool {
        Weak::ptr_eq(&self.lease, &other.lease)
            && self.lane == other.lane
            && self.wake == other.wake
    }
}
impl Eq for DiagnosticScope {}

impl DiagnosticScope {
    pub fn with_registered_diagnostics<T>(
        &self,
        install: impl FnOnce() -> Result<(T, Option<Release>), crate::BrowserFailure>,
    ) -> Result<T, crate::BrowserFailure> {
        use crate::BrowserFailure;
        let resources = self.resources.upgrade().ok_or(BrowserFailure::Denied)?;
        let mut state = resources
            .state
            .lock()
            .map_err(|_| BrowserFailure::Unavailable)?;
        if self
            .lease
            .upgrade()
            .is_none_or(|lease| lease.ended.load(Ordering::Acquire))
            || resources.generation.load(Ordering::Acquire) != self.lane
            || state.wake != self.wake
        {
            return Err(BrowserFailure::Denied);
        }
        let (installed, release) = install()?;
        let previous = release.and_then(|release| state.diagnostics.replace((self.lane, release)));
        drop(state);
        if let Some((_, previous)) = previous {
            previous();
        }
        Ok(installed)
    }
}

type Release = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub(super) struct Resources {
    generation: AtomicU64,
    grant_generation: AtomicU64,
    state: Mutex<ResourceState>,
}

#[derive(Default)]
struct ResourceState {
    wake: u64,
    diagnostic_operations: usize,
    sleep_requested: Option<u64>,
    release: Option<(u64, Release)>,
    diagnostics: Option<(u64, Release)>,
}

impl ResourceState {
    fn sleep(&mut self) -> Option<Release> {
        self.sleep_requested = None;
        self.wake = self.wake.wrapping_add(1);
        self.diagnostics.take().map(|(_, release)| release)
    }
}

impl AttachmentLease {
    pub fn grant_generation(&self) -> u64 {
        self.resources.grant_generation.load(Ordering::Acquire)
    }

    pub(super) fn invalidate_grant(&self) -> u64 {
        self.resources
            .grant_generation
            .fetch_add(1, Ordering::AcqRel)
    }

    pub fn begin_diagnostic_operation(&self) -> Result<DiagnosticOperation, crate::BrowserFailure> {
        let mut state = self
            .resources
            .state
            .lock()
            .map_err(|_| crate::BrowserFailure::Unavailable)?;
        state.diagnostic_operations = state
            .diagnostic_operations
            .checked_add(1)
            .ok_or(crate::BrowserFailure::Capacity)?;
        Ok(DiagnosticOperation {
            resources: self.resources.clone(),
        })
    }

    pub fn resource_generation(&self) -> u64 {
        self.resources.generation.load(Ordering::Acquire)
    }

    pub fn diagnostic_scope(&self) -> Option<DiagnosticScope> {
        let state = self.resources.state.lock().ok()?;
        Some(DiagnosticScope {
            lease: Arc::downgrade(&self.state),
            resources: Arc::downgrade(&self.resources),
            lane: self.resource_generation(),
            wake: state.wake,
        })
    }

    pub fn bind_resources(
        &self,
        generation: u64,
        current: impl FnOnce() -> bool,
        release: Release,
    ) -> Result<(), AttachmentError> {
        let Ok(mut state) = self.resources.state.lock() else {
            release();
            return Err(AttachmentError::Unavailable);
        };
        if self.resource_generation() != generation || !self.is_live() || !current() {
            drop(state);
            release();
            return Err(AttachmentError::Unavailable);
        }
        let previous = state.release.replace((generation, release));
        drop(state);
        if let Some((_, previous)) = previous {
            previous();
        }
        Ok(())
    }

    pub(super) fn release_resources(&self) {
        let generation = self.resources.generation.fetch_add(1, Ordering::AcqRel);
        let releases = self.resources.state.lock().ok().map(|mut state| {
            if state.sleep_requested == Some(generation) {
                state.sleep_requested = None;
            }
            let owned = |held: &mut (u64, Release)| held.0 == generation;
            (
                state.release.take_if(owned),
                state.diagnostics.take_if(owned),
            )
        });
        if let Some((release, diagnostics)) = releases {
            for (_, release) in release.into_iter().chain(diagnostics) {
                release();
            }
        }
    }

    pub fn sleep_diagnostics(&self, generation: Option<u64>) {
        let release = self.resources.state.lock().ok().and_then(|mut state| {
            if generation.is_some_and(|generation| generation != self.resource_generation()) {
                return None;
            }
            if state.diagnostic_operations != 0 {
                state.sleep_requested = Some(self.resource_generation());
                return None;
            }
            state.sleep()
        });
        if let Some(release) = release {
            release();
        }
    }
}

pub struct DiagnosticOperation {
    resources: Arc<Resources>,
}

impl Drop for DiagnosticOperation {
    fn drop(&mut self) {
        let release = self.resources.state.lock().ok().and_then(|mut state| {
            state.diagnostic_operations -= 1;
            if state.diagnostic_operations == 0
                && state.sleep_requested == Some(self.resources.generation.load(Ordering::Acquire))
            {
                state.sleep()
            } else {
                None
            }
        });
        if let Some(release) = release {
            release();
        }
    }
}

impl Drop for Resources {
    fn drop(&mut self) {
        let state = self
            .state
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for (_, release) in state
            .release
            .take()
            .into_iter()
            .chain(state.diagnostics.take())
        {
            release();
        }
    }
}

impl BrowserAttachments {
    pub fn suspend_tab(&self, label: &str) {
        self.each(
            |tab| tab.shows(label),
            |lease| lease.sleep_diagnostics(None),
        );
    }
}
