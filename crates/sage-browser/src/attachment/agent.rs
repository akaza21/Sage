use std::sync::{Arc, atomic::Ordering};

use sage_acp_protocol::contract::{SageChatId, SageProjectId};

use super::types::{MAX_AGENT_TABS_PER_SESSION, MAX_POPUP_TABS_PER_SESSION};
use super::{
    AgentSweepClaim, AttachedTab, AttachmentLease, BrowserAttachments, Chat, Holder, target,
};
use crate::error::AttachmentError;

impl AttachedTab {
    fn is_session(&self, project: &SageProjectId, chat: &SageChatId, session: &str) -> bool {
        self.belongs_to(project, chat)
            && matches!(&self.holder, Holder::Agent(held) if held == session)
    }
}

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
        self.attach_agent_tab((project, chat), session, tab_label, url, revision, None)
            .map(drop)
    }

    pub(super) fn attach_agent_tab(
        &self,
        chat: Chat,
        session: &str,
        tab_label: &str,
        url: &str,
        revision: u64,
        opener: Option<(&str, &AttachmentLease)>,
    ) -> Result<AttachmentLease, AttachmentError> {
        use AttachmentError as E;
        let cap = match opener {
            Some(_) => MAX_POPUP_TABS_PER_SESSION,
            None => MAX_AGENT_TABS_PER_SESSION,
        };
        let number = target(tab_label, url)?;
        let mut tabs = self.tabs.lock().map_err(|_| E::Unavailable)?;
        let same_kind = |tab: &&AttachedTab| {
            tab.is_session(&chat.0, &chat.1, session)
                && tab.lease.opener.is_some() == opener.is_some()
        };
        if tabs.iter().filter(same_kind).count() >= cap {
            return Err(E::CapacityReached);
        }
        if opener.is_some_and(|(_, lease)| !lease.is_live()) {
            return Err(E::Unavailable);
        }
        if tabs
            .iter()
            .any(|tab| tab.is_agents() && tab.lease.tab_number == number)
        {
            return Err(E::AlreadyAttached);
        }
        let lease = AttachmentLease {
            opener: opener.map(|(label, _)| label.to_owned()),
            ..self.lease(tab_label, number, url, revision)
        };
        tabs.push(AttachedTab {
            chat,
            holder: Holder::Agent(session.to_owned()),
            lease: lease.clone(),
        });
        Ok(lease)
    }

    pub fn agent_resolve(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
        tab_number: u64,
    ) -> Option<AttachmentLease> {
        self.live(|tab| {
            tab.lease.tab_number == tab_number && tab.is_session(project, chat, session)
        })
    }

    pub fn agent_detach(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
        tab_number: u64,
    ) {
        self.detach_where(|tab| {
            tab.lease.tab_number == tab_number && tab.is_session(project, chat, session)
        });
    }

    pub fn agent_retire(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
        tab_number: u64,
    ) {
        self.each(
            |tab| tab.lease.tab_number == tab_number && tab.is_session(project, chat, session),
            |lease| lease.retire(),
        );
    }

    pub fn agent_latest(
        &self,
        project: &SageProjectId,
        chat: &SageChatId,
        session: &str,
    ) -> Option<AttachmentLease> {
        self.list(
            |tab| {
                tab.is_session(project, chat, session)
                    && tab.lease.is_live()
                    && tab.lease.opener.is_none()
            },
            |tab| tab.lease.clone(),
        )
        .into_iter()
        .max_by_key(|lease| lease.tab_number)
    }

    pub fn agent_count(&self, project: &SageProjectId, chat: &SageChatId, session: &str) -> usize {
        self.tabs.lock().map_or(MAX_AGENT_TABS_PER_SESSION, |tabs| {
            tabs.iter()
                .filter(|tab| tab.is_session(project, chat, session) && tab.lease.opener.is_none())
                .count()
        })
    }

    pub fn agent_labels_for_chat(&self, project: &SageProjectId, chat: &SageChatId) -> Vec<String> {
        self.list(
            |tab| tab.is_agents() && tab.belongs_to(project, chat),
            |tab| tab.lease.tab_label.clone(),
        )
    }

    pub fn agent_has_label(&self, label: &str) -> bool {
        self.any(|tab| tab.is_agents() && tab.shows(label))
    }

    pub fn agent_claim_sweep(&self, label: &str) -> Option<AgentSweepClaim> {
        let tabs = self.tabs.lock().ok()?;
        let tab = tabs
            .iter()
            .find(|tab| tab.is_agents() && tab.shows(label))?;
        let state = &tab.lease.state;
        state
            .sweeping
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(AgentSweepClaim(Arc::downgrade(state)))
    }

    pub fn agent_retire_label(&self, label: &str) {
        self.each(
            |tab| tab.is_agents() && tab.shows(label),
            |lease| lease.retire(),
        );
    }

    pub fn agent_all_labels(&self) -> Vec<String> {
        self.list(AttachedTab::is_agents, |tab| tab.lease.tab_label.clone())
    }

    pub fn agent_chats(&self) -> Vec<(SageProjectId, SageChatId)> {
        let mut chats = self.list(AttachedTab::is_agents, |tab| tab.chat.clone());
        let mut seen = std::collections::HashSet::new();
        chats.retain(|chat| seen.insert(chat.clone()));
        chats
    }

    pub fn retire_agent_chat(&self, project: &SageProjectId, chat: &SageChatId) {
        self.each(
            |tab| !tab.is_users() && tab.belongs_to(project, chat),
            |lease| lease.retire(),
        );
    }

    pub fn revoke_agent_chat(&self, project: &SageProjectId, chat: &SageChatId) {
        self.revoke(|tab| !tab.is_users() && tab.belongs_to(project, chat));
    }
}
