use std::sync::atomic::Ordering;

use sage_acp_protocol::contract::{SageChatId, SageProjectId};

use super::{AttachmentLease, BrowserAttachments, pinned};

impl AttachmentLease {
    pub fn user_controls(&self) -> bool {
        self.user_control.load(Ordering::Acquire)
    }

    pub(super) fn set_user_control(&self, on: bool) {
        let Ok(mut slot) = self.authority.lock() else {
            self.user_control.store(on, Ordering::Release);
            if on {
                self.active.store(false, Ordering::Release);
            }
            return;
        };
        self.user_control.store(on, Ordering::Release);
        if on {
            if let Some((_, authority)) = slot.take() {
                authority.stop();
            }
            self.stop_retired();
            self.release_resources();
            self.end_developer_mode();
        }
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
        if let Ok(entries) = self.entries.lock() {
            for lease in entries.values() {
                lease.retire();
            }
        }
        if let Ok(entries) = self.agent_entries.lock() {
            for lease in entries.values() {
                lease.retire();
            }
        }
        if let Ok(pinned) = self.pinned_entries.lock() {
            for (_, _, _, lease) in pinned.values() {
                lease.retire();
            }
        }
    }

    pub fn agent_control(&self, tab_label: &str) -> Option<AgentControl> {
        let entries = self.entries.lock().ok()?;
        let agent_entries = self.agent_entries.lock().ok()?;
        let pinned_entries = self.pinned_entries.lock().ok()?;
        let pinned_taken = self.pinned_user_control.lock().ok()?;
        let mut control = None;
        for (project, chat, lease) in entries
            .iter()
            .map(|((project, chat), lease)| (project, chat, lease))
            .chain(
                agent_entries
                    .iter()
                    .map(|((project, chat, _, _), lease)| (project, chat, lease)),
            )
            .chain(
                pinned_entries
                    .values()
                    .map(|(project, chat, _, lease)| (project, chat, lease)),
            )
        {
            if lease.tab_label != tab_label || !lease.is_live() {
                continue;
            }
            let control = control.get_or_insert_with(|| AgentControl {
                project_id: project.clone(),
                chat_id: chat.clone(),
                user_control: true,
                developer_mode: false,
            });
            control.user_control &= lease.user_controls();
            control.developer_mode |= lease.developer_mode_active();
        }
        if control.is_none()
            && let Some((project, chat)) = pinned_taken.get(tab_label)
        {
            control = Some(AgentControl {
                project_id: project.clone(),
                chat_id: chat.clone(),
                user_control: true,
                developer_mode: false,
            });
        }
        control
    }

    pub fn chat_under_user_control(&self, project: &SageProjectId, chat: &SageChatId) -> bool {
        let held = |lease: &AttachmentLease| lease.is_live() && lease.user_controls();
        self.entries.lock().is_ok_and(|entries| {
            entries
                .get(&(project.clone(), chat.clone()))
                .is_some_and(held)
        }) || self.agent_entries.lock().is_ok_and(|entries| {
            entries
                .iter()
                .any(|((owner_project, owner_chat, _, _), lease)| {
                    owner_project == project && owner_chat == chat && held(lease)
                })
        }) || self.pinned_entries.lock().is_ok_and(|entries| {
            entries
                .values()
                .any(|(owner_project, owner_chat, _, lease)| {
                    owner_project == project && owner_chat == chat && held(lease)
                })
        })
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

    fn set_user_control(&self, tab_label: &str, on: bool) -> Vec<(SageProjectId, SageChatId)> {
        let mut chats = Vec::new();
        if let Ok(entries) = self.entries.lock() {
            for (key, lease) in entries.iter() {
                if lease.tab_label == tab_label {
                    lease.set_user_control(on);
                    chats.push(key.clone());
                }
            }
        }
        if let Ok(entries) = self.agent_entries.lock() {
            for ((project, chat, _, _), lease) in entries.iter() {
                if lease.tab_label == tab_label {
                    lease.set_user_control(on);
                    chats.push((project.clone(), chat.clone()));
                } else if lease.opener.as_deref() == Some(tab_label) {
                    lease.set_user_control(on);
                }
            }
        }
        if let Ok(pinned) = self.pinned_entries.lock() {
            for (project, chat, _, lease) in pinned.values() {
                if lease.tab_label == tab_label {
                    lease.set_user_control(on);
                    chats.push((project.clone(), chat.clone()));
                    if on
                        && let Ok(mut taken) = self.pinned_user_control.lock()
                        && (taken.contains_key(tab_label)
                            || taken.len() < pinned::MAX_PINNED_LEASES)
                    {
                        taken.insert(tab_label.to_owned(), (project.clone(), chat.clone()));
                    }
                }
            }
        }
        if !on
            && let Ok(mut taken) = self.pinned_user_control.lock()
            && let Some(owner) = taken.remove(tab_label)
            && !chats.contains(&owner)
        {
            chats.push(owner);
        }
        chats
    }
}
