use std::collections::{HashMap, VecDeque};
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, Ordering},
};

use crate::{
    BrowserScope, bounds::web_address, error::AttachmentError, permission::BrowserAuthority,
};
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
    state: Arc<LeaseState>,
    opener: Option<String>,
    developer: Arc<developer::DeveloperAccess>,
    resources: Arc<resources::Resources>,
}

#[derive(Default)]
struct LeaseState {
    ended: AtomicBool,
    retiring: AtomicBool,
    sweeping: AtomicBool,
    user_control: AtomicBool,
    authority: Mutex<Option<(String, BrowserAuthority)>>,
    retired: Mutex<VecDeque<BrowserAuthority>>,
    last_session: Mutex<Option<String>>,
}

impl LeaseState {
    fn is_live(&self) -> bool {
        !self.ended.load(Ordering::Acquire) && !self.retiring.load(Ordering::Acquire)
    }

    fn user_controls(&self) -> bool {
        self.user_control.load(Ordering::Acquire)
    }
}

pub struct AgentSweepClaim(Weak<LeaseState>);

impl Drop for AgentSweepClaim {
    fn drop(&mut self) {
        if let Some(state) = self.0.upgrade() {
            state.sweeping.store(false, Ordering::Release);
        }
    }
}

impl AttachmentLease {
    pub fn is_live(&self) -> bool {
        self.state.is_live()
    }

    pub fn same_attachment(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state)
    }

    pub fn authority_for(&self, scope: &BrowserScope) -> Option<BrowserAuthority> {
        if scope.tab_id != self.tab_number {
            return None;
        }
        let mut slot = self.state.authority.lock().ok()?;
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
        if let Ok(mut last) = self.state.last_session.lock() {
            *last = Some(scope.session_id.clone());
        }
        Some(authority)
    }

    fn last_session(&self) -> Option<String> {
        self.state.last_session.lock().ok()?.clone()
    }

    pub(super) fn has_live_authority(&self) -> bool {
        self.state.authority.lock().is_ok_and(|slot| slot.is_some())
    }

    fn stop(&self) {
        self.stop_retired();
        let slot = self.state.authority.lock();
        self.state.ended.store(true, Ordering::Release);
        if let Ok(Some((_, authority))) = slot.as_deref() {
            authority.stop();
        }
        self.release_resources();
        self.end_developer_mode();
    }

    fn stop_retired(&self) {
        if let Ok(mut retired) = self.state.retired.lock() {
            retired.drain(..).for_each(|authority| authority.stop());
        }
    }

    fn retire_slot_authority(&self) {
        let Ok(mut slot) = self.state.authority.lock() else {
            return;
        };
        if let Some((_, authority)) = slot.take() {
            authority.navigation_started();
            if let Ok(mut retired) = self.state.retired.lock() {
                if retired.len() == MAX_RETIRED {
                    retired.pop_front();
                }
                retired.push_back(authority);
            }
        }
    }

    fn retire(&self) {
        self.state.retiring.store(true, Ordering::Release);
        self.stop_retired();
        if let Ok(slot) = self.state.authority.lock()
            && let Some((_, authority)) = slot.as_ref()
        {
            authority.stop();
        }
        self.release_resources();
        self.end_developer_mode();
    }

    fn navigation_started(&self) {
        if let Ok(slot) = self.state.authority.lock()
            && let Some((_, authority)) = slot.as_ref()
        {
            authority.navigation_started();
        }
    }
}

type Chat = (SageProjectId, SageChatId);

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Holder {
    User,
    Agent(String),
    Pinned,
}

struct AttachedTab {
    chat: Chat,
    holder: Holder,
    lease: AttachmentLease,
}

impl AttachedTab {
    fn belongs_to(&self, project: &SageProjectId, chat: &SageChatId) -> bool {
        &self.chat.0 == project && &self.chat.1 == chat
    }

    fn is_users(&self) -> bool {
        self.holder == Holder::User
    }

    fn is_agents(&self) -> bool {
        matches!(self.holder, Holder::Agent(_))
    }

    fn shows(&self, label: &str) -> bool {
        self.lease.tab_label == label
    }

    fn opened_from(&self, label: &str) -> bool {
        self.lease.opener.as_deref() == Some(label)
    }

    fn held_by_user(&self) -> bool {
        self.lease.is_live() && self.lease.user_controls()
    }
}

fn tab_number(label: &str) -> Option<u64> {
    label
        .strip_prefix("browser-")?
        .parse()
        .ok()
        .filter(|number| *number > 0)
}

fn target(label: &str, url: &str) -> Result<u64, AttachmentError> {
    tab_number(label)
        .filter(|_| web_address(url).is_some())
        .ok_or(AttachmentError::InvalidTarget)
}

fn stop_where(
    tabs: &mut Vec<AttachedTab>,
    ends: impl Fn(&AttachedTab) -> bool,
) -> Vec<AttachedTab> {
    tabs.extract_if(.., |tab| {
        let ended = ends(tab);
        if ended {
            tab.lease.stop();
        }
        ended
    })
    .collect()
}

#[derive(Default)]
pub struct BrowserAttachments {
    emitter: developer::EmitterSlot,
    tabs: Mutex<Vec<AttachedTab>>,
    pinned_user_control: Mutex<HashMap<String, Chat>>,
    popup_children: Mutex<HashMap<String, String>>,
    hand_backs: Mutex<HashMap<Chat, u64>>,
    agent_actions: Mutex<HashMap<String, popup::AgentActivity>>,
}

impl BrowserAttachments {
    fn lease(&self, label: &str, number: u64, url: &str, revision: u64) -> AttachmentLease {
        AttachmentLease {
            tab_label: label.to_owned(),
            tab_number: number,
            url: url.to_owned(),
            tab_revision: revision,
            state: Arc::default(),
            opener: None,
            developer: Arc::new(developer::DeveloperAccess::new(self.emitter.clone())),
            resources: Arc::default(),
        }
    }

    fn list<T>(
        &self,
        admits: impl Fn(&AttachedTab) -> bool,
        take: impl Fn(&AttachedTab) -> T,
    ) -> Vec<T> {
        self.tabs.lock().map_or_else(
            |_| Vec::new(),
            |tabs| tabs.iter().filter(|tab| admits(tab)).map(take).collect(),
        )
    }

    fn any(&self, admits: impl Fn(&AttachedTab) -> bool) -> bool {
        self.tabs.lock().is_ok_and(|tabs| tabs.iter().any(admits))
    }

    fn live(&self, admits: impl Fn(&AttachedTab) -> bool) -> Option<AttachmentLease> {
        let tabs = self.tabs.lock().ok()?;
        let tab = tabs.iter().find(|tab| admits(tab) && tab.lease.is_live())?;
        Some(tab.lease.clone())
    }

    fn each(
        &self,
        admits: impl Fn(&AttachedTab) -> bool,
        mut change: impl FnMut(&mut AttachmentLease),
    ) {
        if let Ok(mut tabs) = self.tabs.lock() {
            for tab in tabs.iter_mut().filter(|tab| admits(tab)) {
                change(&mut tab.lease);
            }
        }
    }

    fn revoke(&self, ends: impl Fn(&AttachedTab) -> bool) -> Vec<String> {
        self.tabs.lock().map_or_else(
            |_| Vec::new(),
            |mut tabs| {
                stop_where(&mut tabs, ends)
                    .into_iter()
                    .map(|tab| tab.lease.tab_label)
                    .collect()
            },
        )
    }

    fn forget_taken(&self, label: &str) -> Option<Chat> {
        self.pinned_user_control.lock().ok()?.remove(label)
    }

    pub fn attach(
        &self,
        project: SageProjectId,
        chat: SageChatId,
        tab_label: &str,
        url: &str,
        tab_revision: u64,
    ) -> Result<(), AttachmentError> {
        use AttachmentError as E;
        let number = target(tab_label, url)?;
        let mut tabs = self.tabs.lock().map_err(|_| E::Unavailable)?;
        let elsewhere =
            |tab: &AttachedTab| tab.shows(tab_label) && !tab.belongs_to(&project, &chat);
        if tabs.iter().any(|tab| tab.is_agents() && elsewhere(tab)) {
            return Err(E::AlreadyAttached);
        }
        let own = |tab: &AttachedTab| tab.is_users() && tab.belongs_to(&project, &chat);
        if !tabs.iter().any(own)
            && tabs.iter().filter(|tab| tab.is_users()).count() >= MAX_ATTACHMENTS
        {
            return Err(E::CapacityReached);
        }
        if tabs.iter().any(|tab| tab.is_users() && elsewhere(tab)) {
            return Err(E::AlreadyAttached);
        }
        for previous in stop_where(&mut tabs, own) {
            self.drop_joined_popups(&mut tabs, &previous.lease.tab_label);
        }
        for tab in tabs.iter().filter(|tab| tab.shows(tab_label)) {
            tab.lease.set_user_control(false);
        }
        tabs.push(AttachedTab {
            chat: (project, chat),
            holder: Holder::User,
            lease: self.lease(tab_label, number, url, tab_revision),
        });
        drop(tabs);
        self.forget_taken(tab_label);
        Ok(())
    }

    pub fn resolve(&self, project: &SageProjectId, chat: &SageChatId) -> Option<AttachmentLease> {
        self.live(|tab| tab.is_users() && tab.belongs_to(project, chat))
    }

    fn detach_where(&self, ends: impl Fn(&AttachedTab) -> bool) -> Option<String> {
        let mut tabs = self.tabs.lock().ok()?;
        let ended = stop_where(&mut tabs, ends).pop()?.lease;
        self.drop_joined_popups(&mut tabs, &ended.tab_label);
        drop(tabs);
        Some(ended.tab_label)
    }

    pub fn detach(&self, project: &SageProjectId, chat: &SageChatId) -> Option<String> {
        self.detach_where(|tab| tab.is_users() && tab.belongs_to(project, chat))
    }

    pub fn revoke_tab(&self, tab_label: &str) {
        self.forget_popups(tab_label);
        self.revoke(|tab| tab.shows(tab_label) || tab.opened_from(tab_label));
        self.forget_taken(tab_label);
    }

    pub fn navigation_started(&self, tab_label: &str) {
        self.each(
            |tab| tab.shows(tab_label),
            |lease| lease.navigation_started(),
        );
    }

    pub fn navigation_settled(&self, tab_label: &str, url: &str, revision: u64) {
        self.each(
            |tab| tab.shows(tab_label),
            |lease| {
                lease.retire_slot_authority();
                lease.end_developer_mode_unless_on(url);
                lease.url = url.to_owned();
                lease.tab_revision = revision;
            },
        );
    }

    pub fn revoke_other_projects(&self, active_project: &SageProjectId) -> Vec<String> {
        self.revoke(|tab| tab.is_users() && &tab.chat.0 != active_project)
    }
}
