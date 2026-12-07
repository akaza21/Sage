use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use sage_acp_protocol::contract::{SageChatId, SageProjectId};

use super::developer;
use super::types::{MAX_AGENT_TABS_PER_SESSION, MAX_POPUP_TABS_PER_SESSION};
use super::{AgentSweepClaim, AttachmentLease, BrowserAttachments};
use crate::error::AttachmentError;

impl BrowserAttachments {
    pub fn attach_agent(
        &self,
        project: SageProjectId,
        chat: SageChatId,
        session: &str,
        tab_label: &str,
        url: &str,
        revision: u64,
    ) -> Result<(), AttachmentError> {
        self.attach_agent_tab(project, chat, session, tab_label, url, revision, None)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "distinct required inputs; a parameter struct would only rename them"
    )]
    pub(super) fn attach_agent_tab(
        &self,
        project: SageProjectId,
        chat: SageChatId,
        session: &str,
        tab_label: &str,
        url: &str,
        revision: u64,
        opener: Option<(&str, &AttachmentLease)>,
    ) -> Result<(), AttachmentError> {
        let cap = if opener.is_some() {
            MAX_POPUP_TABS_PER_SESSION
        } else {
            MAX_AGENT_TABS_PER_SESSION
        };
        use AttachmentError as E;
        let number = tab_label
            .strip_prefix("browser-")
            .and_then(|value| value.parse::<u64>().ok())
            .filter(|number| *number > 0)
            .ok_or(E::InvalidTarget)?;
        let parsed = url::Url::parse(url).map_err(|_| E::InvalidTarget)?;
        if !matches!(parsed.scheme(), "http" | "https")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
        {
            return Err(E::InvalidTarget);
        }
        let mut entries = self.agent_entries.lock().map_err(|_| E::Unavailable)?;
        if entries
            .iter()
            .filter(|((p, c, s, _), lease)| {
                p == &project
                    && c == &chat
                    && s == session
                    && lease.opener.is_some() == opener.is_some()
            })
            .count()
            >= cap
        {
            return Err(E::CapacityReached);
        }
        if opener.is_some_and(|(_, lease)| !lease.is_live()) {
            return Err(E::Unavailable);
        }
        if entries.keys().any(|(_, _, _, id)| *id == number) {
            return Err(E::AlreadyAttached);
        }
        entries.insert(
            (project, chat, session.to_owned(), number),
            AttachmentLease {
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
                opener: opener.map(|(label, _)| label.to_owned()),
                developer: Arc::new(developer::DeveloperAccess::new(
                    self.developer_registry.clone(),
                    tab_label,
                )),
                resources: Arc::default(),
            },
        );
        Ok(())
    }

    pub fn agent_resolve(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
        tab_number: u64,
    ) -> Option<AttachmentLease> {
        self.agent_entries
            .lock()
            .ok()?
            .get(&(
                project.clone(),
                chat.clone(),
                session.to_owned(),
                tab_number,
            ))
            .filter(|lease| lease.is_live())
            .cloned()
    }

    pub fn agent_detach(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
        tab_number: u64,
    ) {
        let lease = self.agent_entries.lock().ok().and_then(|mut entries| {
            let key = (
                project.clone(),
                chat.clone(),
                session.to_owned(),
                tab_number,
            );
            entries.get(&key)?.stop_or_hand_off();
            entries.remove(&key)
        });
        if let Some(lease) = lease {
            self.drop_joined_popups(&lease.tab_label);
        }
    }

    pub fn agent_retire(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
        tab_number: u64,
    ) {
        if let Ok(entries) = self.agent_entries.lock()
            && let Some(lease) = entries.get(&(
                project.clone(),
                chat.clone(),
                session.to_owned(),
                tab_number,
            ))
        {
            lease.retire();
        }
    }

    pub fn agent_latest(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
    ) -> Option<AttachmentLease> {
        self.agent_entries
            .lock()
            .ok()?
            .iter()
            .filter(|((p, c, s, _), lease)| {
                p == project
                    && c == chat
                    && s == session
                    && lease.is_live()
                    && lease.opener.is_none()
            })
            .max_by_key(|((_, _, _, number), _)| *number)
            .map(|(_, lease)| lease.clone())
    }

    pub fn agent_count(&self, project: &SageProjectId, chat: &SageChatId, session: &str) -> usize {
        self.agent_entries
            .lock()
            .map(|entries| {
                entries
                    .iter()
                    .filter(|((p, c, s, _), lease)| {
                        p == project && c == chat && s == session && lease.opener.is_none()
                    })
                    .count()
            })
            .unwrap_or(MAX_AGENT_TABS_PER_SESSION)
    }

    pub fn agent_labels_for_chat(&self, project: &SageProjectId, chat: &SageChatId) -> Vec<String> {
        self.agent_entries
            .lock()
            .map(|entries| {
                entries
                    .iter()
                    .filter(|((p, c, _, _), _)| p == project && c == chat)
                    .map(|(_, lease)| lease.tab_label.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn agent_has_label(&self, label: &str) -> bool {
        self.agent_entries
            .lock()
            .is_ok_and(|entries| entries.values().any(|lease| lease.tab_label == label))
    }

    pub fn agent_claim_sweep(&self, label: &str) -> Option<AgentSweepClaim> {
        let entries = self.agent_entries.lock().ok()?;
        let lease = entries.values().find(|lease| lease.tab_label == label)?;
        lease
            .sweeping
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(AgentSweepClaim {
            sweeping: Arc::clone(&lease.sweeping),
        })
    }

    pub fn agent_retire_label(&self, label: &str) {
        if let Ok(entries) = self.agent_entries.lock()
            && let Some(lease) = entries.values().find(|lease| lease.tab_label == label)
        {
            lease.retire();
        }
    }

    pub fn agent_all_labels(&self) -> Vec<String> {
        self.agent_entries
            .lock()
            .map(|entries| {
                entries
                    .values()
                    .map(|lease| lease.tab_label.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn agent_chats(&self) -> Vec<(SageProjectId, SageChatId)> {
        self.agent_entries
            .lock()
            .map(|entries| {
                let mut chats = std::collections::HashSet::new();
                for (project, chat, _, _) in entries.keys() {
                    chats.insert((project.clone(), chat.clone()));
                }
                chats.into_iter().collect()
            })
            .unwrap_or_default()
    }

    pub fn retire_agent_chat(&self, project: &SageProjectId, chat: &SageChatId) {
        if let Ok(entries) = self.agent_entries.lock() {
            for ((p, c, _, _), lease) in entries.iter() {
                if p == project && c == chat {
                    lease.retire();
                }
            }
        }
        if let Ok(pinned) = self.pinned_entries.lock() {
            for (p, c, _, lease) in pinned.values() {
                if p == project && c == chat {
                    lease.retire();
                }
            }
        }
    }

    pub fn revoke_agent_chat(&self, project: &SageProjectId, chat: &SageChatId) {
        if let Ok(mut entries) = self.agent_entries.lock() {
            entries.retain(|(p, c, _, _), lease| {
                if p == project && c == chat {
                    lease.stop();
                    false
                } else {
                    true
                }
            });
        }
        if let Ok(mut pinned) = self.pinned_entries.lock() {
            pinned.retain(|_, (p, c, _, lease)| {
                if p == project && c == chat {
                    lease.stop();
                    false
                } else {
                    true
                }
            });
        }
    }
}
