use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use super::Resources;
use crate::attachment::AttachmentLease;
use crate::attachment::types::DeveloperRelease;

#[derive(Clone)]
pub struct DeveloperScope {
    identity: Arc<AtomicBool>,
    resources: std::sync::Weak<Resources>,
    lane: u64,
    grant: u64,
    access: std::sync::Weak<super::super::developer::DeveloperAccess>,
}

impl DeveloperScope {
    pub fn with_live<T>(
        &self,
        label: &str,
        issue: impl FnOnce() -> Result<T, crate::BrowserFailure>,
    ) -> Result<T, crate::BrowserFailure> {
        self.with_access(|access| access.with_live(label, issue))
    }

    pub fn bind(&self, release: DeveloperRelease) -> Result<(), crate::BrowserFailure> {
        self.with_access(|access| access.bind(release))
    }

    fn with_access<T>(
        &self,
        issue: impl FnOnce(
            &super::super::developer::DeveloperAccess,
        ) -> Result<T, crate::BrowserFailure>,
    ) -> Result<T, crate::BrowserFailure> {
        use crate::BrowserFailure;
        let resources = self.resources.upgrade().ok_or(BrowserFailure::Denied)?;
        let _state = resources
            .state
            .lock()
            .map_err(|_| BrowserFailure::Unavailable)?;
        if !self.identity.load(Ordering::Acquire)
            || resources.generation.load(Ordering::Acquire) != self.lane
            || resources.grant_generation.load(Ordering::Acquire) != self.grant
        {
            return Err(BrowserFailure::Denied);
        }
        let access = self.access.upgrade().ok_or(BrowserFailure::Denied)?;
        issue(&access)
    }
}

impl AttachmentLease {
    pub fn developer_scope(&self) -> DeveloperScope {
        DeveloperScope {
            identity: self.active.clone(),
            resources: Arc::downgrade(&self.resources),
            lane: self.resource_generation(),
            grant: self.grant_generation(),
            access: Arc::downgrade(&self.developer),
        }
    }

    pub(in crate::attachment) fn release_developer_resources(&self) {
        self.developer.release_ungranted();
    }

    pub(in crate::attachment) fn sleep_developer_resources(&self, lane: Option<u64>) {
        if lane.is_none_or(|lane| lane == self.resource_generation()) {
            self.developer.sleep();
        }
    }
}
