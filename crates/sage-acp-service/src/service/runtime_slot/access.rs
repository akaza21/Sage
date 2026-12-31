use super::*;

impl RuntimeSlot {
    pub(crate) fn active(&self) -> Option<Arc<RuntimeHost>> {
        match &*self.lock() {
            State::Held { phase, .. } => phase.host().cloned(),
            _ => None,
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active().is_some()
    }

    pub(crate) fn owner(&self) -> Option<RuntimeOwner> {
        match &*self.lock() {
            State::Held { owner, .. } => Some(owner.clone()),
            State::Stopping { owner, .. } => owner.clone(),
            State::Empty | State::Stopped => None,
        }
    }

    pub(crate) fn runs(&self, owner: &RuntimeOwner) -> bool {
        matches!(
            self.lock().held(owner),
            Ok(Phase::Claimed(_) | Phase::Recovery(_) | Phase::StartingRecovery)
        )
    }

    pub(crate) fn is_empty(&self) -> bool {
        matches!(&*self.lock(), State::Empty)
    }

    pub(crate) fn is_stopped(&self) -> bool {
        matches!(&*self.lock(), State::Stopped)
    }

    pub(crate) fn launched_full_access(&self) -> bool {
        self.launched_full_access
            .load(std::sync::atomic::Ordering::Acquire)
    }

    pub(crate) fn set_launched_full_access(&self, full_access: bool) {
        self.launched_full_access
            .store(full_access, std::sync::atomic::Ordering::Release);
    }
}
