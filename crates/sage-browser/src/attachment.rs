use std::collections::{HashMap, VecDeque};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use crate::{BrowserScope, error::AttachmentError, permission::BrowserAuthority};
use sage_acp_protocol::contract::{SageChatId, SageProjectId};

const MAX_ATTACHMENTS: usize = 8;
const MAX_RETIRED: usize = 4;
pub(crate) const MAX_POPUP_TABS_PER_SESSION: usize = 2;
pub const MAX_AGENT_TABS_PER_SESSION: usize = 8;
mod agent;
mod control;
#[cfg(test)]
mod control_tests;
#[cfg(test)]
mod detach_tests;
mod developer;
mod pinned;
#[cfg(test)]
mod pinned_tests;
mod popup;
mod resources;
pub use control::AgentControl;
#[cfg(windows)]
pub use developer::DeveloperCommand;
pub use popup::AgentAction;
#[cfg(windows)]
pub use resources::DeveloperScope;
pub use resources::DiagnosticScope;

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_opened_tabs_are_session_bound_and_capped_without_replacing_user_attachment() {
        let registry = BrowserAttachments::default();
        let project = SageProjectId::parse("project-one").unwrap();
        let chat = SageChatId::parse("chat-one").unwrap();
        registry
            .attach(
                project.clone(),
                chat.clone(),
                "browser-7",
                "https://example.com/",
                1,
            )
            .unwrap();
        for number in 8..16 {
            assert!(
                registry
                    .attach_agent(
                        project.clone(),
                        chat.clone(),
                        "session-1",
                        &format!("browser-{number}"),
                        "https://example.com/",
                        1
                    )
                    .is_ok()
            );
        }
        assert!(
            registry
                .attach_agent(
                    project.clone(),
                    chat.clone(),
                    "session-1",
                    "browser-16",
                    "https://example.com/",
                    1
                )
                .is_err()
        );
        assert_eq!(registry.resolve(&project, &chat).unwrap().tab_number, 7);
        assert_eq!(
            registry
                .agent_resolve(&project, &chat, "session-1", 9)
                .unwrap()
                .tab_number,
            9
        );
        assert!(
            registry
                .attach(
                    project.clone(),
                    SageChatId::parse("chat-two").unwrap(),
                    "browser-8",
                    "https://example.com/",
                    1
                )
                .is_err()
        );
        assert!(
            registry
                .agent_resolve(&project, &chat, "session-2", 9)
                .is_none()
        );
        registry.revoke_tab("browser-9");
        assert!(
            registry
                .agent_resolve(&project, &chat, "session-1", 9)
                .is_none()
        );
        assert!(
            registry
                .attach_agent(
                    project,
                    chat,
                    "session-1",
                    "browser-16",
                    "https://example.com/",
                    1
                )
                .is_ok()
        );
    }

    #[test]
    fn detaching_one_agent_tab_stops_only_its_lease() {
        let registry = BrowserAttachments::default();
        let project = SageProjectId::parse("project-one").unwrap();
        let chat = SageChatId::parse("chat-one").unwrap();
        for number in [8, 9] {
            registry
                .attach_agent(
                    project.clone(),
                    chat.clone(),
                    "session-1",
                    &format!("browser-{number}"),
                    "https://example.com/",
                    1,
                )
                .unwrap();
        }
        let detached = registry
            .agent_resolve(&project, &chat, "session-1", 8)
            .unwrap();
        let labels = registry.agent_labels_for_chat(&project, &chat);
        assert_eq!(labels.len(), 2);
        assert!(labels.contains(&"browser-8".to_owned()));
        assert!(labels.contains(&"browser-9".to_owned()));
        registry.agent_detach(&project, &chat, "session-1", 8);
        assert!(!detached.is_live());
        assert!(
            registry
                .agent_resolve(&project, &chat, "session-1", 8)
                .is_none()
        );
        assert!(
            registry
                .agent_resolve(&project, &chat, "session-1", 9)
                .is_some()
        );
    }

    #[test]
    fn retiring_agent_tab_rejects_later_turn_lookup_but_keeps_capacity_reserved() {
        let registry = BrowserAttachments::default();
        let project = SageProjectId::parse("project-one").unwrap();
        let chat = SageChatId::parse("chat-one").unwrap();
        registry
            .attach_agent(
                project.clone(),
                chat.clone(),
                "session-1",
                "browser-8",
                "https://example.com/",
                1,
            )
            .unwrap();
        registry.agent_retire(&project, &chat, "session-1", 8);
        assert!(
            registry
                .agent_resolve(&project, &chat, "session-1", 8)
                .is_none()
        );
        assert!(
            registry
                .agent_latest(&project, &chat, "session-1")
                .is_none()
        );
        assert_eq!(registry.agent_count(&project, &chat, "session-1"), 1);
        assert!(registry.agent_has_label("browser-8"));
    }

    #[test]
    fn no_attach_is_inert_and_a_foreign_chat_cannot_resolve_another_chats_tab() {
        let registry = BrowserAttachments::default();
        let project = SageProjectId::parse("project-one").unwrap();
        let chat = SageChatId::parse("chat-one").unwrap();
        let foreign = SageChatId::parse("chat-two").unwrap();
        assert!(registry.resolve(&project, &chat).is_none());
        registry
            .attach(
                project.clone(),
                chat.clone(),
                "browser-7",
                "https://example.com/page",
                3,
            )
            .unwrap();
        assert!(registry.resolve(&project, &foreign).is_none());
        let lease = registry.resolve(&project, &chat).unwrap();
        assert_eq!(lease.tab_number, 7);
        assert!(lease.is_live());
        let _ = registry.detach(&project, &chat);
        assert!(!lease.is_live());
        assert!(registry.resolve(&project, &chat).is_none());
    }

    #[test]
    fn switching_projects_revokes_other_projects_browser_lease() {
        let registry = BrowserAttachments::default();
        let project = SageProjectId::parse("project-one").unwrap();
        let other = SageProjectId::parse("project-two").unwrap();
        let chat = SageChatId::parse("chat-one").unwrap();
        registry
            .attach(
                project.clone(),
                chat.clone(),
                "browser-7",
                "https://example.com",
                1,
            )
            .unwrap();
        let lease = registry.resolve(&project, &chat).unwrap();
        registry.revoke_other_projects(&other);
        assert!(!lease.is_live());
        assert!(registry.resolve(&project, &chat).is_none());
    }

    #[test]
    fn project_switch_keeps_retiring_agent_tab_tracked_for_service_cleanup() {
        let registry = BrowserAttachments::default();
        let project = SageProjectId::parse("project-one").unwrap();
        let other = SageProjectId::parse("project-two").unwrap();
        let chat = SageChatId::parse("chat-one").unwrap();
        registry
            .attach_agent(
                project.clone(),
                chat.clone(),
                "session-1",
                "browser-8",
                "https://example.com/",
                1,
            )
            .unwrap();
        registry.agent_retire(&project, &chat, "session-1", 8);
        registry.revoke_other_projects(&other);
        assert!(registry.agent_has_label("browser-8"));
    }

    #[test]
    fn duplicate_sweep_cannot_claim_a_lease_until_its_owner_finishes() {
        let registry = BrowserAttachments::default();
        let project = SageProjectId::parse("project-one").unwrap();
        let chat = SageChatId::parse("chat-one").unwrap();
        registry
            .attach_agent(
                project.clone(),
                chat.clone(),
                "session-1",
                "browser-8",
                "https://example.com/",
                1,
            )
            .unwrap();
        registry.agent_retire(&project, &chat, "session-1", 8);
        let claim = registry.agent_claim_sweep("browser-8").unwrap();
        assert!(registry.agent_claim_sweep("browser-8").is_none());
        assert!(registry.agent_has_label("browser-8"));
        drop(claim);
        let panic = std::panic::catch_unwind(|| {
            let _claim = registry.agent_claim_sweep("browser-8").unwrap();
            panic!("cancelled sweep");
        });
        assert!(panic.is_err());
        assert!(registry.agent_claim_sweep("browser-8").is_some());
    }

    #[test]
    fn navigation_stops_authority_but_keeps_attached_tab() {
        let registry = BrowserAttachments::default();
        let project = SageProjectId::parse("project-one").unwrap();
        let chat = SageChatId::parse("chat-one").unwrap();
        registry
            .attach(
                project.clone(),
                chat.clone(),
                "browser-7",
                "https://example.com/page",
                3,
            )
            .unwrap();
        let lease = registry.resolve(&project, &chat).unwrap();
        let authority = lease
            .authority_for(&BrowserScope {
                session_id: "session-1".into(),
                tab_id: 7,
            })
            .unwrap();
        registry.navigation_started("browser-7");
        assert!(registry.resolve(&project, &chat).is_some());
        assert!(
            authority
                .liveness_for(&crate::permission::BrowserPermissionPrompt {
                    scope: BrowserScope {
                        session_id: "session-1".into(),
                        tab_id: 7,
                    },
                    origin: "https://example.com".into(),
                    operation: "snapshotPage",
                })
                .is_none()
        );
        registry.navigation_settled("browser-7", "https://other.example/", 5);
        let settled = registry.resolve(&project, &chat).unwrap();
        assert_eq!(settled.url, "https://other.example/");
        assert_eq!(settled.tab_revision, 5);
        assert!(settled.is_live());
    }

    #[test]
    fn tab_scoped_stop_revokes_the_current_chat_after_reattachment() {
        let registry = BrowserAttachments::default();
        let project = SageProjectId::parse("project-one").unwrap();
        let first = SageChatId::parse("chat-one").unwrap();
        let second = SageChatId::parse("chat-two").unwrap();
        registry
            .attach(
                project.clone(),
                first.clone(),
                "browser-7",
                "https://example.com",
                1,
            )
            .unwrap();
        let _ = registry.detach(&project, &first);
        registry
            .attach(
                project.clone(),
                second.clone(),
                "browser-7",
                "https://example.com",
                1,
            )
            .unwrap();
        let current = registry.resolve(&project, &second).unwrap();
        registry.revoke_tab("browser-7");
        assert!(!current.is_live());
        assert!(registry.resolve(&project, &second).is_none());
    }
}
