use super::{DeveloperAccess, DeveloperGrant, TabGrants};

impl TabGrants {
    pub(super) fn release_ungranted(&mut self) {
        if !self.grants.values().any(DeveloperGrant::is_live)
            && let Some(release) = self.release.take()
        {
            release(true);
        }
    }
}

impl DeveloperAccess {
    pub(in crate::attachment) fn release_ungranted(&self) {
        if let Ok(mut tab) = self.tab.lock() {
            tab.release_ungranted();
        }
    }

    pub(in crate::attachment) fn sleep(&self) {
        if let Ok(tab) = self.tab.lock()
            && let Some(release) = &tab.release
        {
            release(false);
        }
    }
}

impl Drop for DeveloperAccess {
    fn drop(&mut self) {
        let grant = self
            .tab
            .lock()
            .ok()
            .and_then(|mut tab| tab.grants.remove(&self.key()));
        self.release_ungranted();
        drop(grant);
    }
}
