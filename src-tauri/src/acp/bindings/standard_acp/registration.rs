//! Shared admission-state machine for curated Standard ACP bindings
//! (Antigravity, OpenCode).

use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};

use crate::harness_discovery::InstalledHarness;

use super::AdmittedStandardAcpBinding;

#[derive(Debug)]
enum RegistrationState<E> {
    Pending,
    Unavailable(E),
    Admitted {
        binding: Arc<AdmittedStandardAcpBinding>,
    },
}

#[derive(Debug)]
pub(super) struct StandardAcpRegistrationCore<E> {
    state: Mutex<RegistrationState<E>>,
}

impl<E: Copy> StandardAcpRegistrationCore<E> {
    pub(super) fn startup() -> Self {
        Self {
            state: Mutex::new(RegistrationState::Pending),
        }
    }

    #[cfg(test)]
    pub(super) fn admitted_with(binding: Arc<AdmittedStandardAcpBinding>) -> Self {
        Self {
            state: Mutex::new(RegistrationState::Admitted { binding }),
        }
    }

    pub(super) fn apply_discovery(
        &self,
        discovered: Option<&InstalledHarness>,
        absent: E,
        missing_version: E,
        drift: E,
        admit_fn: impl FnOnce(&Path, &str) -> Result<Arc<AdmittedStandardAcpBinding>, E>,
    ) {
        *self.lock_state(drift) = discovered.map_or(
            RegistrationState::Unavailable(absent),
            |discovered| match &discovered.version {
                Some(version) => admit_fn(&discovered.executable, version)
                    .map_or_else(RegistrationState::Unavailable, |binding| {
                        RegistrationState::Admitted { binding }
                    }),
                None => RegistrationState::Unavailable(missing_version),
            },
        );
    }

    pub(super) fn refresh(
        &self,
        pending: E,
        drift: E,
    ) -> Result<Arc<AdmittedStandardAcpBinding>, E> {
        let binding = match &*self.lock_state(drift) {
            RegistrationState::Pending => return Err(pending),
            RegistrationState::Unavailable(reason) => return Err(*reason),
            RegistrationState::Admitted { binding } => Arc::clone(binding),
        };
        let refreshed = binding
            .revalidate()
            .map(|()| Arc::clone(&binding))
            .map_err(|_| drift);
        let mut state = self.lock_state(drift);
        match &*state {
            RegistrationState::Admitted { binding: current } if Arc::ptr_eq(current, &binding) => {
                match refreshed {
                    Ok(binding) => {
                        *state = RegistrationState::Admitted {
                            binding: Arc::clone(&binding),
                        };
                        Ok(binding)
                    }
                    Err(reason) => {
                        *state = RegistrationState::Unavailable(reason);
                        Err(reason)
                    }
                }
            }
            RegistrationState::Pending => Err(pending),
            RegistrationState::Unavailable(reason) => Err(*reason),
            RegistrationState::Admitted { .. } => Err(drift),
        }
    }

    pub(super) fn is_available(&self, drift: E) -> bool {
        matches!(*self.lock_state(drift), RegistrationState::Admitted { .. })
    }

    pub(super) fn admitted(&self, drift: E) -> Option<Arc<AdmittedStandardAcpBinding>> {
        match &*self.lock_state(drift) {
            RegistrationState::Admitted { binding } => Some(Arc::clone(binding)),
            RegistrationState::Pending | RegistrationState::Unavailable(_) => None,
        }
    }

    pub(super) fn unavailable(&self, pending: E, drift: E) -> Option<E> {
        match *self.lock_state(drift) {
            RegistrationState::Pending => Some(pending),
            RegistrationState::Unavailable(reason) => Some(reason),
            RegistrationState::Admitted { .. } => None,
        }
    }

    fn lock_state(&self, drift: E) -> MutexGuard<'_, RegistrationState<E>> {
        match self.state.lock() {
            Ok(state) => state,
            Err(poisoned) => {
                let mut state = poisoned.into_inner();
                *state = RegistrationState::Unavailable(drift);
                state
            }
        }
    }
}
