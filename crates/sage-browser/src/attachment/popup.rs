use std::time::{Duration, Instant};

use sage_acp_protocol::contract::{SageChatId, SageProjectId};

use super::{AttachmentLease, BrowserAttachments};

pub(super) const AGENT_ACTION_WINDOW: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(super) struct AgentActivity {
    in_flight: u32,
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
        self.agent_entries.lock().map_or_else(
            |_| Vec::new(),
            |entries| {
                entries
                    .values()
                    .filter(|lease| lease.opener.as_deref() == Some(opener))
                    .map(|lease| lease.tab_label.clone())
                    .collect()
            },
        )
    }

    pub(super) fn drop_joined_popups(&self, opener: &str) {
        self.forget_popups(opener);
        if let Ok(mut entries) = self.agent_entries.lock() {
            entries.retain(|_, lease| {
                if lease.opener.as_deref() == Some(opener) {
                    lease.stop();
                    false
                } else {
                    true
                }
            });
        }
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
        let Some((project, chat, session, opener_lease)) = self.opener_lease(&opener, turn_running)
        else {
            forget();
            return false;
        };
        let root = opener_lease.opener.clone().unwrap_or(opener);
        let joined = self
            .attach_agent_tab(
                project.clone(),
                chat.clone(),
                &session,
                child,
                url,
                revision,
                Some((&root, &opener_lease)),
            )
            .is_ok();
        if joined
            && opener_lease.user_controls()
            && let Some(number) = child
                .strip_prefix("browser-")
                .and_then(|value| value.parse::<u64>().ok())
            && let Some(lease) = self.agent_resolve(&project, &chat, &session, number)
        {
            lease.set_user_control(true);
        }
        if joined
            || url::Url::parse(url).is_ok_and(|parsed| matches!(parsed.scheme(), "http" | "https"))
        {
            forget();
        }
        joined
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
    ) -> Option<(SageProjectId, SageChatId, String, AttachmentLease)> {
        let user = self.entries.lock().ok().and_then(|entries| {
            entries.iter().find_map(|((project, chat), lease)| {
                (lease.tab_label == opener && lease.is_live()).then(|| {
                    lease
                        .last_session()
                        .map(|session| (project.clone(), chat.clone(), session, lease.clone()))
                })?
            })
        });
        user.or_else(|| {
            self.agent_entries.lock().ok().and_then(|entries| {
                entries
                    .iter()
                    .find_map(|((project, chat, session, _), lease)| {
                        (lease.tab_label == opener && lease.is_live()).then(|| {
                            (
                                project.clone(),
                                chat.clone(),
                                session.clone(),
                                lease.clone(),
                            )
                        })
                    })
            })
        })
        .filter(|(project, chat, session, _)| turn_running(project, chat, session))
    }
}
