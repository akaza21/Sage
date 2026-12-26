use std::sync::{Arc, Mutex};

use super::{AttachmentLease, BrowserAttachments, Holder};
use crate::developer;

pub(super) type GrantAudit = Arc<dyn Fn(developer::CdpAuditOutcome) -> bool + Send + Sync>;

pub(super) type AgentControlEmitter = Arc<dyn Fn(&str) + Send + Sync>;

pub(super) type EmitterSlot = Arc<Mutex<Option<AgentControlEmitter>>>;

pub(super) struct DeveloperAccess {
    grant: Mutex<Option<DeveloperGrant>>,
    emit: EmitterSlot,
}

impl DeveloperAccess {
    pub(super) fn new(emit: EmitterSlot) -> Self {
        Self {
            grant: Mutex::default(),
            emit,
        }
    }

    fn announce(&self, tab: &str) {
        if let Some(emit) = self.emit.lock().ok().and_then(|slot| slot.clone()) {
            emit(tab);
        }
    }
}

struct DeveloperGrant {
    origin: String,
    audit: GrantAudit,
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
    pub fn grant_developer_mode_audited_at(
        &self,
        session: &str,
        origin: &str,
        generation: u64,
        resource_generation: u64,
        grant_generation: u64,
        audit: GrantAudit,
    ) -> bool {
        let Ok(slot) = self.state.authority.lock() else {
            return false;
        };
        if !self.is_live()
            || self.user_controls()
            || slot.as_ref().is_none_or(|(held, _)| held != session)
            || origin_of(&self.url).as_deref() != Some(origin)
        {
            return false;
        }
        let Ok(mut grant) = self.developer.grant.lock() else {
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
        let previous = grant.replace(DeveloperGrant {
            origin: origin.to_owned(),
            audit,
        });
        self.developer.announce(&self.tab_label);
        drop(grant);
        drop(slot);
        drop(previous);
        true
    }

    pub fn developer_mode_active(&self) -> bool {
        self.is_live()
            && !self.user_controls()
            && self
                .developer
                .grant
                .lock()
                .is_ok_and(|grant| grant.is_some())
    }

    pub(super) fn end_developer_mode(&self) -> bool {
        self.end_developer_mode_if(|grant| grant.is_some())
    }

    pub(super) fn end_developer_mode_unless_on(&self, url: &str) {
        let incoming = origin_of(url);
        let moved = origin_of(&self.url) != incoming;
        self.end_developer_mode_if(|grant| {
            moved || grant.is_some_and(|grant| incoming.as_ref() != Some(&grant.origin))
        });
    }

    fn end_developer_mode_if(&self, ends: impl FnOnce(Option<&DeveloperGrant>) -> bool) -> bool {
        let ended = self.developer.grant.lock().ok().and_then(|mut slot| {
            ends(slot.as_ref()).then(|| {
                let grant = slot.take();
                if grant.is_some() {
                    self.developer.announce(&self.tab_label);
                }
                self.invalidate_grant();
                grant
            })
        });
        ended.is_some()
    }
}

impl BrowserAttachments {
    pub fn set_agent_control_emitter(&self, emit: AgentControlEmitter) {
        if let Ok(mut slot) = self.emitter.lock() {
            *slot = Some(emit);
        }
    }

    pub fn end_developer_mode(&self) -> Vec<String> {
        self.list(|tab| tab.holder != Holder::Pinned, |tab| tab.lease.clone())
            .into_iter()
            .filter_map(|lease| {
                let ended = lease.end_developer_mode();
                let authority = lease
                    .state
                    .authority
                    .lock()
                    .ok()
                    .and_then(|slot| slot.as_ref().map(|(_, authority)| authority.clone()));
                if let Some(authority) = authority {
                    authority.fence();
                }
                ended.then_some(lease.tab_label)
            })
            .collect()
    }
}
