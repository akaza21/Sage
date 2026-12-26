use std::sync::atomic::Ordering;

use sage_acp_protocol::contract::{SageChatId, SageProjectId};

use super::{AttachmentLease, BrowserAttachments, Chat, Holder, pinned};

impl AttachmentLease {
    pub fn user_controls(&self) -> bool {
        self.state.user_controls()
    }

    pub(super) fn set_user_control(&self, on: bool) {
        let slot = self.state.authority.lock();
        self.state.user_control.store(on, Ordering::Release);
        if !on {
            return;
        }
        let Ok(mut slot) = slot else {
            self.state.ended.store(true, Ordering::Release);
            return;
        };
        if let Some((_, authority)) = slot.take() {
            authority.stop();
        }
        self.stop_retired();
        self.release_resources();
        self.end_developer_mode();
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentControl {
    pub project_id: SageProjectId,
    pub chat_id: SageChatId,
    pub user_control: bool,
    pub developer_mode: bool,
}

impl BrowserAttachments {
    pub fn retire_all(&self) {
        self.each(|_| true, |lease| lease.retire());
    }

    pub fn agent_control(&self, tab_label: &str) -> Option<AgentControl> {
        let tabs = self.tabs.lock().ok()?;
        let taken = self.pinned_user_control.lock().ok()?;
        let live = || {
            tabs.iter()
                .filter(|tab| tab.shows(tab_label) && tab.lease.is_live())
        };
        let first = live().min_by(|one, other| one.holder.cmp(&other.holder));
        let (project_id, chat_id) = first
            .map(|tab| &tab.chat)
            .or_else(|| taken.get(tab_label))?
            .clone();
        Some(AgentControl {
            project_id,
            chat_id,
            user_control: live().all(|tab| tab.lease.user_controls()),
            developer_mode: live().any(|tab| tab.lease.developer_mode_active()),
        })
    }

    pub fn chat_under_user_control(&self, project: &SageProjectId, chat: &SageChatId) -> bool {
        self.any(|tab| tab.belongs_to(project, chat) && tab.held_by_user())
    }

    pub fn take_over(&self, tab_label: &str) -> bool {
        !self.set_user_control(tab_label, true).is_empty()
    }

    pub fn hand_back(&self, tab_label: &str) -> bool {
        let chats = self.set_user_control(tab_label, false);
        if let Ok(mut hand_backs) = self.hand_backs.lock() {
            for chat in &chats {
                let count = hand_backs.entry(chat.clone()).or_default();
                *count = count.wrapping_add(1);
            }
        }
        !chats.is_empty()
    }

    pub fn hand_back_generation(&self, project: &SageProjectId, chat: &SageChatId) -> u64 {
        self.hand_backs
            .lock()
            .ok()
            .and_then(|hand_backs| hand_backs.get(&(project.clone(), chat.clone())).copied())
            .unwrap_or(0)
    }

    fn set_user_control(&self, tab_label: &str, on: bool) -> Vec<Chat> {
        let mut chats = Vec::new();
        if let Ok(tabs) = self.tabs.lock() {
            for tab in tabs.iter() {
                if !tab.shows(tab_label) && !tab.opened_from(tab_label) {
                    continue;
                }
                tab.lease.set_user_control(on);
                if !tab.shows(tab_label) {
                    continue;
                }
                chats.push(tab.chat.clone());
                if on
                    && tab.holder == Holder::Pinned
                    && let Ok(mut taken) = self.pinned_user_control.lock()
                    && (taken.contains_key(tab_label) || taken.len() < pinned::MAX_PINNED_LEASES)
                {
                    taken.insert(tab_label.to_owned(), tab.chat.clone());
                }
            }
        }
        if !on
            && let Some(owner) = self.forget_taken(tab_label)
            && !chats.contains(&owner)
        {
            chats.push(owner);
        }
        chats
    }
}
