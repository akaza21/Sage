use std::collections::{HashMap, VecDeque};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use crate::{BrowserScope, error::AttachmentError, permission::BrowserAuthority};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};

const MAX_ATTACHMENTS: usize = 8;
const MAX_RETIRED: usize = 4;
mod agent;
pub(crate) mod control;
pub(crate) mod developer;
mod pinned;
pub(crate) mod popup;
pub(crate) mod resources;
pub(crate) mod types;
pub(crate) use resources::DiagnosticScope;

#[derive(Clone)]
pub struct AttachmentLease {
    pub tab_label: String,
    pub tab_number: u64,
    pub url: String,
    pub tab_revision: u64,
    active: Arc<AtomicBool>,
    retiring: Arc<AtomicBool>,
    sweeping: Arc<AtomicBool>,
    user_control: Arc<AtomicBool>,
    authority: Arc<Mutex<Option<(String, BrowserAuthority)>>>,
    retired: Arc<Mutex<VecDeque<BrowserAuthority>>>,
    last_session: Arc<Mutex<Option<String>>>,
    opener: Option<String>,
    developer: Arc<developer::DeveloperAccess>,
    resources: Arc<resources::Resources>,
}

pub struct AgentSweepClaim {
    sweeping: Arc<AtomicBool>,
}

impl Drop for AgentSweepClaim {
    fn drop(&mut self) {
        self.sweeping.store(false, Ordering::Release);
    }
}

impl AttachmentLease {
    pub fn is_live(&self) -> bool {
        self.active.load(Ordering::Acquire) && !self.retiring.load(Ordering::Acquire)
    }

    pub fn same_attachment(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.active, &other.active)
    }

    pub fn authority_for(&self, scope: &BrowserScope) -> Option<BrowserAuthority> {
        if scope.tab_id != self.tab_number {
            return None;
        }
        let mut slot = self.authority.lock().ok()?;
        if !self.is_live() || self.user_controls() {
            return None;
        }
        if let Some((session, authority)) = slot.as_ref() {
            if session == &scope.session_id {
                return Some(authority.clone());
            }
            authority.stop();
            self.release_resources();
            self.end_developer_mode();
        }
        let authority =
            BrowserAuthority::attached(scope.clone(), &self.url, self.tab_revision).ok()?;
        *slot = Some((scope.session_id.clone(), authority.clone()));
        if let Ok(mut last) = self.last_session.lock() {
            *last = Some(scope.session_id.clone());
        }
        Some(authority)
    }

    fn last_session(&self) -> Option<String> {
        self.last_session.lock().ok()?.clone()
    }

    fn stop(&self) {
        self.stop_retired();
        let Ok(slot) = self.authority.lock() else {
            self.active.store(false, Ordering::Release);
            self.release_resources();
            self.end_developer_mode();
            return;
        };
        self.active.store(false, Ordering::Release);
        if let Some((_, authority)) = slot.as_ref() {
            authority.stop();
        }
        self.release_resources();
        self.end_developer_mode();
    }

    fn stop_retired(&self) {
        if let Ok(mut retired) = self.retired.lock() {
            retired.drain(..).for_each(|authority| authority.stop());
        }
    }

    fn retire_slot_authority(&self) {
        let Ok(mut slot) = self.authority.lock() else {
            return;
        };
        if let Some((_, authority)) = slot.take() {
            authority.navigation_started();
            if let Ok(mut retired) = self.retired.lock() {
                if retired.len() == MAX_RETIRED {
                    retired.pop_front();
                }
                retired.push_back(authority);
            }
        }
    }

    fn retire(&self) {
        self.retiring.store(true, Ordering::Release);
        self.stop_retired();
        if let Ok(slot) = self.authority.lock()
            && let Some((_, authority)) = slot.as_ref()
        {
            authority.stop();
        }
        self.release_resources();
        self.end_developer_mode();
    }

    fn navigation_started(&self) {
        if let Ok(slot) = self.authority.lock()
            && let Some((_, authority)) = slot.as_ref()
        {
            authority.navigation_started();
        }
    }
}

#[derive(Default)]
pub struct BrowserAttachments {
    developer_registry: Arc<developer::DeveloperRegistry>,
    entries: Mutex<HashMap<(SageProjectId, SageChatId), AttachmentLease>>,
    agent_entries: Mutex<HashMap<(SageProjectId, SageChatId, String, u64), AttachmentLease>>,
    pinned_entries: Mutex<HashMap<u64, (SageProjectId, SageChatId, String, AttachmentLease)>>,
    pinned_user_control: Mutex<HashMap<String, (SageProjectId, SageChatId)>>,
    popup_children: Mutex<HashMap<String, String>>,
    hand_backs: Mutex<HashMap<(SageProjectId, SageChatId), u64>>,
    agent_actions: Mutex<HashMap<String, popup::AgentActivity>>,
}

impl BrowserAttachments {
    pub fn attach(
        &self,
        project: SageProjectId,
        chat: SageChatId,
        tab_label: &str,
        url: &str,
        tab_revision: u64,
    ) -> Result<(), AttachmentError> {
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
        if self
            .agent_entries
            .lock()
            .map_err(|_| E::Unavailable)?
            .iter()
            .any(|((owner_project, owner_chat, _, _), lease)| {
                lease.tab_label == tab_label && (owner_project != &project || owner_chat != &chat)
            })
        {
            return Err(E::AlreadyAttached);
        }
        let mut entries = self.entries.lock().map_err(|_| E::Unavailable)?;
        let key = (project, chat);
        if !entries.contains_key(&key) && entries.len() >= MAX_ATTACHMENTS {
            return Err(E::CapacityReached);
        }
        if entries
            .iter()
            .any(|(other, lease)| other != &key && lease.tab_label == tab_label)
        {
            return Err(E::AlreadyAttached);
        }
        if let Some(previous) = entries.remove(&key) {
            previous.stop_or_hand_off();
            self.drop_joined_popups(&previous.tab_label);
        }
        entries.insert(
            key,
            AttachmentLease {
                tab_label: tab_label.to_owned(),
                tab_number: number,
                url: url.to_owned(),
                tab_revision,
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
            },
        );
        drop(entries);
        if let Ok(agent_entries) = self.agent_entries.lock() {
            for lease in agent_entries
                .values()
                .filter(|lease| lease.tab_label == tab_label)
            {
                lease.set_user_control(false);
            }
        }
        if let Ok(pinned) = self.pinned_entries.lock() {
            for (_, _, _, lease) in pinned
                .values()
                .filter(|(_, _, _, lease)| lease.tab_label == tab_label)
            {
                lease.set_user_control(false);
            }
        }
        if let Ok(mut taken) = self.pinned_user_control.lock() {
            taken.remove(tab_label);
        }
        Ok(())
    }

    pub fn resolve(&self, project: &SageProjectId, chat: &SageChatId) -> Option<AttachmentLease> {
        let entries = self.entries.lock().ok()?;
        entries
            .get(&(project.clone(), chat.clone()))
            .filter(|lease| lease.is_live())
            .cloned()
    }

    pub fn detach(&self, project: &SageProjectId, chat: &SageChatId) -> Option<String> {
        let lease = self.entries.lock().ok().and_then(|mut entries| {
            let key = (project.clone(), chat.clone());
            entries.get(&key)?.stop_or_hand_off();
            entries.remove(&key)
        })?;
        self.drop_joined_popups(&lease.tab_label);
        Some(lease.tab_label)
    }

    pub fn revoke_tab(&self, tab_label: &str) {
        self.forget_popups(tab_label);
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|_, lease| {
                if lease.tab_label == tab_label {
                    lease.stop();
                    false
                } else {
                    true
                }
            });
        }
        if let Ok(mut entries) = self.agent_entries.lock() {
            entries.retain(|_, lease| {
                if lease.tab_label == tab_label || lease.opener.as_deref() == Some(tab_label) {
                    lease.stop();
                    false
                } else {
                    true
                }
            });
        }
        if let Ok(mut pinned) = self.pinned_entries.lock() {
            pinned.retain(|_, (_, _, _, lease)| {
                if lease.tab_label == tab_label {
                    lease.stop();
                    false
                } else {
                    true
                }
            });
        }
        if let Ok(mut taken) = self.pinned_user_control.lock() {
            taken.remove(tab_label);
        }
    }

    pub fn navigation_started(&self, tab_label: &str) {
        if let Ok(entries) = self.entries.lock() {
            for lease in entries
                .values()
                .filter(|lease| lease.tab_label == tab_label)
            {
                lease.navigation_started();
            }
        }
        if let Ok(entries) = self.agent_entries.lock() {
            for lease in entries
                .values()
                .filter(|lease| lease.tab_label == tab_label)
            {
                lease.navigation_started();
            }
        }
        if let Ok(pinned) = self.pinned_entries.lock() {
            for (_, _, _, lease) in pinned
                .values()
                .filter(|(_, _, _, lease)| lease.tab_label == tab_label)
            {
                lease.navigation_started();
            }
        }
    }

    pub fn navigation_settled(&self, tab_label: &str, url: &str, revision: u64) {
        if let Ok(mut entries) = self.entries.lock() {
            for lease in entries
                .values_mut()
                .filter(|lease| lease.tab_label == tab_label)
            {
                lease.retire_slot_authority();
                lease.end_developer_mode_unless_on(url);
                lease.url = url.to_owned();
                lease.tab_revision = revision;
            }
        }
        if let Ok(mut entries) = self.agent_entries.lock() {
            for lease in entries
                .values_mut()
                .filter(|lease| lease.tab_label == tab_label)
            {
                lease.retire_slot_authority();
                lease.end_developer_mode_unless_on(url);
                lease.url = url.to_owned();
                lease.tab_revision = revision;
            }
        }
        if let Ok(mut pinned) = self.pinned_entries.lock() {
            for (_, _, _, lease) in pinned
                .values_mut()
                .filter(|(_, _, _, lease)| lease.tab_label == tab_label)
            {
                lease.retire_slot_authority();
                lease.end_developer_mode_unless_on(url);
                lease.url = url.to_owned();
                lease.tab_revision = revision;
            }
        }
    }

    pub fn revoke_other_projects(&self, active_project: &SageProjectId) -> Vec<String> {
        let mut labels = Vec::new();
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|(project, _), lease| {
                if project == active_project {
                    true
                } else {
                    lease.stop();
                    labels.push(lease.tab_label.clone());
                    false
                }
            });
        }
        labels
    }
}
