use std::time::{Duration, Instant};

use sage_acp_protocol::contract::{SageChatId, SageProjectId};

use super::{AttachedTab, AttachmentLease, BrowserAttachments, Chat, Holder, stop_where};

pub(super) const AGENT_ACTION_WINDOW: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct AgentActivity {
    pub(super) in_flight: u32,
    ended: Option<Instant>,
}

pub struct AgentAction<'a> {
    registry: &'a BrowserAttachments,
    label: String,
}

impl Drop for AgentAction<'_> {
    fn drop(&mut self) {
        if let Ok(mut actions) = self.registry.agent_actions.lock()
            && let Some(activity) = actions.get_mut(&self.label)
        {
            activity.in_flight = activity.in_flight.saturating_sub(1);
            activity.ended = Some(Instant::now());
        }
    }
}

pub(super) const MAX_POPUP_CHILDREN: usize = 16;

pub(super) type TurnRunning<'a> = &'a dyn Fn(&SageProjectId, &SageChatId, &str) -> bool;

impl BrowserAttachments {
    pub fn begin_agent_action(&self, label: &str) -> AgentAction<'_> {
        if let Ok(mut actions) = self.agent_actions.lock() {
            let activity = actions.entry(label.to_owned()).or_default();
            activity.in_flight = activity.in_flight.saturating_add(1);
        }
        AgentAction {
            registry: self,
            label: label.to_owned(),
        }
    }

    pub(crate) fn agent_acted_recently(&self, label: &str, now: Instant) -> bool {
        self.agent_actions.lock().is_ok_and(|actions| {
            actions.get(label).is_some_and(|activity| {
                activity.in_flight > 0
                    || activity.ended.is_some_and(|ended| {
                        now.saturating_duration_since(ended) <= AGENT_ACTION_WINDOW
                    })
            })
        })
    }

    pub fn joined_popups(&self, opener: &str) -> Vec<String> {
        self.list(
            |tab| tab.opened_from(opener),
            |tab| tab.lease.tab_label.clone(),
        )
    }

    pub(super) fn drop_joined_popups(&self, tabs: &mut Vec<AttachedTab>, opener: &str) {
        self.forget_popups(opener);
        stop_where(tabs, |tab| tab.opened_from(opener));
    }

    pub fn adopt_popup(
        &self,
        opener: &str,
        child: &str,
        settled: Option<(&str, u64)>,
        turn_running: TurnRunning<'_>,
    ) -> bool {
        if opener == child
            || !self.agent_acted_recently(opener, Instant::now())
            || self.opener_lease(opener, turn_running).is_none()
        {
            return false;
        }
        if let Ok(mut children) = self.popup_children.lock() {
            if children.len() >= MAX_POPUP_CHILDREN && !children.contains_key(child) {
                return false;
            }
            children.insert(child.to_owned(), opener.to_owned());
        }
        settled.is_some_and(|(url, revision)| self.join_popup(child, url, revision, turn_running))
    }

    pub fn join_popup(
        &self,
        child: &str,
        url: &str,
        revision: u64,
        turn_running: TurnRunning<'_>,
    ) -> bool {
        let Some(opener) = self
            .popup_children
            .lock()
            .ok()
            .and_then(|children| children.get(child).cloned())
        else {
            return false;
        };
        let forget = || {
            if let Ok(mut children) = self.popup_children.lock() {
                children.remove(child);
            }
        };
        if self.agent_control(child).is_some() {
            forget();
            return false;
        }
        let Some((chat, session, opener_lease)) = self.opener_lease(&opener, turn_running) else {
            forget();
            return false;
        };
        let root = opener_lease.opener.clone().unwrap_or(opener);
        let joined = self.attach_agent_tab(
            chat,
            &session,
            child,
            url,
            revision,
            Some((&root, &opener_lease)),
        );
        if let Ok(lease) = &joined
            && opener_lease.user_controls()
        {
            lease.set_user_control(true);
        }
        if joined.is_ok()
            || url::Url::parse(url).is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https"))
        {
            forget();
        }
        joined.is_ok()
    }

    pub(super) fn forget_popups(&self, label: &str) {
        if let Ok(mut children) = self.popup_children.lock() {
            children.retain(|child, opener| child != label && opener != label);
        }
        if let Ok(mut actions) = self.agent_actions.lock()
            && actions
                .get(label)
                .is_some_and(|activity| activity.in_flight == 0)
        {
            actions.remove(label);
        }
    }

    fn opener_lease(
        &self,
        opener: &str,
        turn_running: TurnRunning<'_>,
    ) -> Option<(Chat, String, AttachmentLease)> {
        let tabs = self.tabs.lock().ok()?;
        let (tab, session) = tabs
            .iter()
            .filter(|tab| tab.shows(opener) && tab.lease.is_live())
            .filter_map(|tab| {
                let session = match &tab.holder {
                    Holder::User => tab.lease.last_session()?,
                    Holder::Agent(session) => session.clone(),
                    Holder::Pinned => return None,
                };
                Some((tab, session))
            })
            .min_by(|(one, _), (other, _)| one.holder.cmp(&other.holder))?;
        let (chat, lease) = (tab.chat.clone(), tab.lease.clone());
        drop(tabs);
        turn_running(&chat.0, &chat.1, &session).then_some((chat, session, lease))
    }
}
