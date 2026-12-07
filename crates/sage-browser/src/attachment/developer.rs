use std::collections::HashMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

use super::types::DeveloperRelease;
use super::{AttachmentLease, BrowserAttachments};
use crate::developer;

pub(crate) mod command;
mod session;

pub(super) type GrantAudit = Arc<dyn Fn(developer::CdpAuditOutcome) -> bool + Send + Sync>;

pub(super) type AgentControlEmitter = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Default)]
pub(super) struct DeveloperRegistry {
    emit: Mutex<Option<AgentControlEmitter>>,
    tabs: Mutex<HashMap<String, std::sync::Weak<Mutex<TabGrants>>>>,
}

#[derive(Default)]
struct TabGrants {
    grants: HashMap<usize, DeveloperGrant>,
    release: Option<DeveloperRelease>,
}

pub(super) struct DeveloperAccess {
    tab: Arc<Mutex<TabGrants>>,
    key: Arc<()>,
    label: String,
    events: Arc<DeveloperRegistry>,
}

impl DeveloperAccess {
    pub(super) fn new(events: Arc<DeveloperRegistry>, label: &str) -> Self {
        let tab = {
            let mut tabs = events
                .tabs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            tabs.retain(|_, tab| tab.strong_count() != 0);
            match tabs.get(label).and_then(std::sync::Weak::upgrade) {
                Some(tab) => tab,
                None => {
                    let tab = Arc::new(Mutex::new(TabGrants::default()));
                    tabs.insert(label.to_owned(), Arc::downgrade(&tab));
                    tab
                }
            }
        };
        Self {
            tab,
            key: Arc::new(()),
            label: label.to_owned(),
            events,
        }
    }

    fn key(&self) -> usize {
        Arc::as_ptr(&self.key) as usize
    }

    fn transition(
        &self,
        tab: &str,
        tab_grants: &mut TabGrants,
        next: Option<DeveloperGrant>,
    ) -> Option<DeveloperGrant> {
        let previous = tab_grants.grants.remove(&self.key());
        let changed = previous.is_some() || next.is_some();
        if let Some(next) = next {
            tab_grants.grants.insert(self.key(), next);
        }
        if changed && let Some(emit) = self.events.emit.lock().ok().and_then(|slot| slot.clone()) {
            emit(tab);
        }
        tab_grants.release_ungranted();
        previous
    }
}

struct DeveloperGrant {
    identity: Arc<()>,
    session: String,
    origin: String,
    audit: GrantAudit,
    active: std::sync::Weak<AtomicBool>,
    retiring: std::sync::Weak<AtomicBool>,
    user_control: std::sync::Weak<AtomicBool>,
    commands: usize,
    draining: bool,
    revoked: bool,
}

impl DeveloperGrant {
    fn is_live(&self) -> bool {
        !self.revoked
            && self
                .active
                .upgrade()
                .is_some_and(|active| active.load(Ordering::Acquire))
            && self
                .retiring
                .upgrade()
                .is_some_and(|retiring| !retiring.load(Ordering::Acquire))
            && self
                .user_control
                .upgrade()
                .is_some_and(|paused| !paused.load(Ordering::Acquire))
    }
}

impl Drop for DeveloperGrant {
    fn drop(&mut self) {
        (self.audit)(developer::CdpAuditOutcome::Revoked);
    }
}

fn origin_of(url: &str) -> Option<String> {
    url::Url::parse(url)
        .ok()
        .map(|url| url.origin().ascii_serialization())
}

impl AttachmentLease {
    #[cfg(any(test, feature = "test-support"))]
    pub fn grant_developer_mode(&self, session: &str, origin: &str) -> bool {
        self.grant_developer_mode_at(session, origin, developer::switch_generation())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn grant_developer_mode_at(
        &self,
        session: &str,
        origin: &str,
        generation: u64,
    ) -> bool {
        self.grant_developer_mode_audited_at(
            session,
            origin,
            generation,
            self.resource_generation(),
            self.grant_generation(),
            Arc::new(|_| true),
        )
    }

    pub fn grant_developer_mode_audited_at(
        &self,
        session: &str,
        origin: &str,
        generation: u64,
        resource_generation: u64,
        grant_generation: u64,
        audit: GrantAudit,
    ) -> bool {
        let Ok(slot) = self.authority.lock() else {
            return false;
        };
        if !self.is_live()
            || self.user_controls()
            || slot.as_ref().is_none_or(|(held, _)| held != session)
            || origin_of(&self.url).as_deref() != Some(origin)
        {
            return false;
        }
        let Ok(mut grant) = self.developer.tab.lock() else {
            return false;
        };
        if !developer::switch_is_current(generation)
            || self.resource_generation() != resource_generation
            || self.grant_generation() != grant_generation
        {
            return false;
        }
        if !audit(developer::CdpAuditOutcome::Granted) {
            return false;
        }
        let previous = self.developer.transition(
            &self.tab_label,
            &mut grant,
            Some(DeveloperGrant {
                identity: Arc::new(()),
                session: session.to_owned(),
                origin: origin.to_owned(),
                audit,
                active: Arc::downgrade(&self.active),
                retiring: Arc::downgrade(&self.retiring),
                user_control: Arc::downgrade(&self.user_control),
                commands: 0,
                draining: false,
                revoked: false,
            }),
        );
        drop(grant);
        drop(slot);
        drop(previous);
        true
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn developer_granted(&self, session: &str, origin: &str) -> bool {
        self.is_live()
            && !self.user_controls()
            && self.developer.tab.lock().is_ok_and(|grant| {
                grant
                    .grants
                    .get(&self.developer.key())
                    .is_some_and(|grant| grant.session == session && grant.origin == origin)
            })
    }

    pub fn developer_mode_active(&self) -> bool {
        self.is_live()
            && !self.user_controls()
            && self
                .developer
                .tab
                .lock()
                .is_ok_and(|grant| grant.grants.contains_key(&self.developer.key()))
    }

    pub(super) fn end_developer_mode(&self) -> bool {
        let ended = self.developer.tab.lock().ok().and_then(|mut grant| {
            self.developer
                .transition(&self.tab_label, &mut grant, None)
                .map(|grant| (grant, self.invalidate_grant()))
        });
        let had_grant = ended.is_some();
        if ended.is_some() {
            self.release_developer_resources();
        }
        drop(ended);
        had_grant
    }

    pub(super) fn end_developer_mode_unless_on(&self, url: &str) {
        let incoming = origin_of(url);
        let changed = origin_of(&self.url) != incoming;
        let ended = self.developer.tab.lock().ok().and_then(|mut grant| {
            if changed
                || grant
                    .grants
                    .get(&self.developer.key())
                    .is_some_and(|grant| incoming.as_deref() != Some(grant.origin.as_str()))
            {
                Some((
                    self.developer.transition(&self.tab_label, &mut grant, None),
                    self.invalidate_grant(),
                ))
            } else {
                None
            }
        });
        if ended.is_some() {
            self.release_developer_resources();
        }
        drop(ended);
    }
}

impl BrowserAttachments {
    pub fn set_agent_control_emitter(&self, emit: AgentControlEmitter) {
        if let Ok(mut slot) = self.developer_registry.emit.lock() {
            *slot = Some(emit);
        }
    }

    pub fn end_developer_mode(&self) -> Vec<String> {
        let mut leases = Vec::new();
        if let Ok(entries) = self.entries.lock() {
            leases.extend(entries.values().cloned());
        }
        if let Ok(entries) = self.agent_entries.lock() {
            leases.extend(entries.values().cloned());
        }
        let mut labels = Vec::new();
        for lease in leases {
            if lease.end_developer_mode() {
                labels.push(lease.tab_label.clone());
            }
            let authority = lease
                .authority
                .lock()
                .ok()
                .and_then(|slot| slot.as_ref().map(|(_, authority)| authority.clone()));
            if let Some(authority) = authority {
                authority.fence();
            }
        }
        labels
    }
}

#[cfg(test)]
#[path = "developer_tests.rs"]
mod tests;
