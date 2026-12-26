use super::*;

impl BrowserDispatchPermit {
    pub(super) fn names(&self, state: &AuthorityState) -> bool {
        (state.active || (state.handing_off && self.elevated_is_current.is_some()))
            && state.scope == self.scope
            && state.revision == self.revision
            && state.owner_generation == self.owner_generation
    }

    fn admits(&self, state: &AuthorityState) -> bool {
        self.names(state)
            && holds(&self.guards.tab)
            && holds(&self.guards.witness)
            && holds(&self.elevated_is_current)
    }

    pub fn with_live_lock<T>(
        &self,
        issue: impl FnOnce() -> Result<T, BrowserFailure>,
    ) -> Result<T, BrowserFailure> {
        if !self.owner_current() {
            return Err(BrowserFailure::Denied);
        }
        let state = self.authority.state()?;
        if !self.admits(&state) {
            return Err(BrowserFailure::Denied);
        }
        issue()
    }

    pub fn is_live(&self) -> bool {
        self.authority
            .state()
            .is_ok_and(|state| self.admits(&state))
    }

    pub(super) fn owner_current(&self) -> bool {
        holds(&self.guards.owner)
    }

    pub fn mark_issued(&self) {
        self.issued.store(true, Ordering::Release);
    }

    pub fn revoked_failure(&self) -> BrowserFailure {
        if self.issued.load(Ordering::Acquire) {
            BrowserFailure::OutcomeUnknown
        } else {
            BrowserFailure::Denied
        }
    }

    pub fn was_invalidated_by_navigation(&self) -> bool {
        self.authority.was_invalidated_by_navigation(self.revision)
            && holds(&self.elevated_is_current)
    }

    pub fn revoke(&self) {
        self.authority.stop();
    }
}
