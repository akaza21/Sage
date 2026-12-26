use sage_acp_protocol::contract::{SageChatId, SageProjectId};

use super::{AttachedTab, AttachmentLease, BrowserAttachments, Holder, tab_number};
use crate::{BrowserFailure, bounds::web_address};

pub(super) const MAX_PINNED_LEASES: usize = 64;

impl BrowserAttachments {
    pub fn tab_under_user_control(&self, tab_label: &str) -> bool {
        self.any(|tab| tab.shows(tab_label) && tab.held_by_user())
            || self
                .pinned_user_control
                .lock()
                .is_ok_and(|taken| taken.contains_key(tab_label))
    }

    pub fn attach_pinned_agent(
        &self,
        project: SageProjectId,
        chat: SageChatId,
        tab_label: &str,
        url: &str,
        revision: u64,
    ) -> Result<AttachmentLease, BrowserFailure> {
        use BrowserFailure as F;
        let number = tab_number(tab_label).ok_or(F::Unavailable)?;
        web_address(url).ok_or(F::InvalidRequest)?;
        let mut tabs = self.tabs.lock().map_err(|_| F::Unavailable)?;
        let pinned = |tab: &&AttachedTab| tab.holder == Holder::Pinned;
        if tabs
            .iter()
            .any(|tab| !pinned(&tab) && tab.shows(tab_label) && tab.held_by_user())
            || self
                .pinned_user_control
                .lock()
                .map_err(|_| F::Unavailable)?
                .contains_key(tab_label)
        {
            return Err(F::UserControl);
        }
        if tabs
            .iter()
            .filter(pinned)
            .any(|tab| tab.lease.tab_number == number)
        {
            return Err(F::Unavailable);
        }
        if tabs.iter().filter(pinned).count() >= MAX_PINNED_LEASES {
            return Err(F::Capacity);
        }
        let lease = self.lease(tab_label, number, url, revision);
        tabs.push(AttachedTab {
            chat: (project, chat),
            holder: Holder::Pinned,
            lease: lease.clone(),
        });
        Ok(lease)
    }

    pub fn detach_pinned_agent(&self, expected: &AttachmentLease) {
        self.revoke(|tab| tab.holder == Holder::Pinned && tab.lease.same_attachment(expected));
    }
}
