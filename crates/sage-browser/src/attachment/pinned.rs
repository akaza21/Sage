use std::sync::{Arc, Mutex, atomic::AtomicBool};

use sage_acp_protocol::contract::{SageChatId, SageProjectId};

use super::developer;
use super::{AttachmentLease, BrowserAttachments};
use crate::BrowserFailure;

pub(super) const MAX_PINNED_LEASES: usize = 64;

impl BrowserAttachments {
    pub fn tab_under_user_control(&self, tab_label: &str) -> bool {
        let held = |lease: &AttachmentLease| {
            lease.tab_label == tab_label && lease.is_live() && lease.user_controls()
        };
        if self
            .entries
            .lock()
            .is_ok_and(|entries| entries.values().any(held))
        {
            return true;
        }
        if self
            .agent_entries
            .lock()
            .is_ok_and(|entries| entries.values().any(held))
        {
            return true;
        }
        if self
            .pinned_entries
            .lock()
            .is_ok_and(|entries| entries.values().any(|(_, _, _, lease)| held(lease)))
        {
            return true;
        }
        self.pinned_user_control
            .lock()
            .is_ok_and(|taken| taken.contains_key(tab_label))
    }

    pub fn attach_pinned_agent(
        &self,
        project: SageProjectId,
        chat: SageChatId,
        session: &str,
        tab_label: &str,
        url: &str,
        revision: u64,
    ) -> Result<AttachmentLease, BrowserFailure> {
        let number = tab_label
            .strip_prefix("browser-")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|number| *number > 0)
            .ok_or(BrowserFailure::Unavailable)?;
        let parsed = url::Url::parse(url).map_err(|_| BrowserFailure::InvalidRequest)?;
        if !matches!(parsed.scheme(), "http" | "https")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err(BrowserFailure::InvalidRequest);
        }
        let user_held = |lease: &AttachmentLease| {
            lease.tab_label == tab_label && lease.is_live() && lease.user_controls()
        };
        if self
            .entries
            .lock()
            .map_err(|_| BrowserFailure::Unavailable)?
            .values()
            .any(user_held)
            || self
                .agent_entries
                .lock()
                .map_err(|_| BrowserFailure::Unavailable)?
                .values()
                .any(user_held)
        {
            return Err(BrowserFailure::UserControl);
        }
        let mut pinned = self
            .pinned_entries
            .lock()
            .map_err(|_| BrowserFailure::Unavailable)?;
        if self
            .pinned_user_control
            .lock()
            .map_err(|_| BrowserFailure::Unavailable)?
            .contains_key(tab_label)
        {
            return Err(BrowserFailure::UserControl);
        }
        if pinned.contains_key(&number) {
            return Err(BrowserFailure::Unavailable);
        }
        if pinned.len() >= MAX_PINNED_LEASES {
            return Err(BrowserFailure::Capacity);
        }
        let lease = AttachmentLease {
            tab_label: tab_label.to_owned(),
            tab_number: number,
            url: url.to_owned(),
            tab_revision: revision,
            active: Arc::new(AtomicBool::new(true)),
            retiring: Arc::new(AtomicBool::new(false)),
            sweeping: Arc::new(AtomicBool::new(false)),
            user_control: Arc::new(AtomicBool::new(false)),
            authority: Arc::new(Mutex::new(None)),
            retired: Arc::default(),
            last_session: Arc::default(),
            opener: None,
            developer: Arc::new(developer::DeveloperAccess::new(
                self.developer_registry.clone(),
                tab_label,
            )),
            resources: Arc::default(),
        };
        pinned.insert(number, (project, chat, session.to_owned(), lease.clone()));
        Ok(lease)
    }

    pub fn detach_pinned_agent(&self, tab_number: u64, expected: &AttachmentLease) {
        if let Ok(mut pinned) = self.pinned_entries.lock()
            && pinned
                .get(&tab_number)
                .is_some_and(|(_, _, _, lease)| lease.same_attachment(expected))
        {
            if let Some((_, _, _, lease)) = pinned.get(&tab_number) {
                lease.stop_or_hand_off();
            }
            pinned.remove(&tab_number);
        }
    }
}
