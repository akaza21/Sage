//! Scoped leases for pinned-app tool calls.
//!
//! Pinned apps are shared across chats and stay warm between calls, so each
//! call acquires a temporary lease for its duration and releases it on drop
//! without closing the underlying tab. User takeover state persists in
//! `pinned_user_control` across lease teardown until the user hands the tab
//! back, closes the tab, or explicitly re-attaches it.

use super::*;
use crate::acp::browser::BrowserFailure;

/// Bounded to match `crate::browser::pinned_apps::MAX_PINNED_APPS`.
pub(super) const MAX_PINNED_LEASES: usize = 64;

impl BrowserAttachments {
    /// Returns whether any live attachment or persistent pinned-app takeover
    /// currently marks `tab_label` as under user control.
    pub(crate) fn tab_under_user_control(&self, tab_label: &str) -> bool {
        let held = |lease: &AttachmentLease| {
            lease.tab_label == tab_label && lease.is_live() && lease.user_controls()
        };
        // Lock order: entries -> agent_entries -> pinned_entries -> pinned_user_control.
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

    /// Acquires a scoped lease for a single pinned-app call.
    ///
    /// Unlike `attach_agent`, pinned-app leases are kept in `pinned_entries`
    /// so they never count against `MAX_AGENT_TABS_PER_SESSION`, never hijack
    /// a chat's default agent tab, and are never swept/closed when a chat ends.
    pub(crate) fn attach_pinned_agent(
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
        // Check user control under strict lock order before publishing a lease.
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

    /// Releases a scoped pinned-app lease on drop without closing the tab or
    /// clearing any `pinned_user_control` takeover recorded while it was live.
    pub(crate) fn detach_pinned_agent(&self, tab_number: u64, expected: &AttachmentLease) {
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
