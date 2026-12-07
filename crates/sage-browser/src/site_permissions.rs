use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

pub(crate) use crate::error::{SitePermissionError, SitePermissionStoreError};
use sage_core::browser_url::admit_url;

pub const MAX_SITE_PERMISSIONS: usize = 256;
pub const MAX_SITE_ORIGIN_BYTES: usize = 512;

pub trait SitePermissionStore: Send {
    fn saved(&self) -> Result<Vec<(String, PermissionKind, Decision)>, SitePermissionStoreError>;
    fn put(
        &self,
        origin: &str,
        kind: PermissionKind,
        decision: Decision,
    ) -> Result<(), SitePermissionStoreError>;
    fn delete(&self, origin: &str, kind: PermissionKind) -> Result<(), SitePermissionStoreError>;
    fn clear(&self) -> Result<(), SitePermissionStoreError>;
}

const MAX_PENDING_PERMISSIONS: usize = 8;
const MAX_WAITERS_PER_PERMISSION: usize = 8;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Ord, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionKind {
    Camera,
    Microphone,
    Geolocation,
    Notifications,
    ClipboardRead,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Decision {
    Allow,
    Deny,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionPrompt {
    pub id: u64,
    pub tab_id: String,
    pub origin: String,
    pub kind: PermissionKind,
}

pub enum RequestOutcome {
    Allow,
    Deny,
    Prompt(PermissionPrompt),
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionDecisionView {
    pub origin: String,
    pub kind: PermissionKind,
    pub decision: Decision,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionSnapshot {
    pub tab_id: String,
    pub origin: String,
    pub pending: Vec<PermissionPrompt>,
    pub decisions: Vec<PermissionDecisionView>,
    pub stale_access: bool,
}

pub fn site_origin(source: &str) -> Option<String> {
    let origin = admit_url(source).ok()?.origin().ascii_serialization();
    (origin.len() <= MAX_SITE_ORIGIN_BYTES).then_some(origin)
}

#[derive(Default)]
pub struct SitePermissions {
    next_id: u64,
    saved: BTreeMap<(String, PermissionKind), Decision>,
    store: Option<Box<dyn SitePermissionStore>>,
    pending: BTreeMap<u64, PermissionPrompt>,
    waiters: BTreeMap<u64, usize>,
    pub active_origin: BTreeMap<String, String>,
    closing_tabs: BTreeSet<String>,
    stale_tabs: BTreeMap<String, Option<u64>>,
}

impl SitePermissions {
    pub fn attach_store(
        &mut self,
        store: impl SitePermissionStore + 'static,
    ) -> Result<(), SitePermissionStoreError> {
        let rows = store.saved()?;
        let mut saved = BTreeMap::new();
        for (origin, kind, decision) in rows {
            if site_origin(&origin).as_deref() == Some(origin.as_str()) {
                saved.insert((origin, kind), decision);
            } else {
                store.delete(&origin, kind)?;
            }
        }
        self.saved = saved;
        self.store = Some(Box::new(store));
        Ok(())
    }

    pub fn request(
        &mut self,
        tab_id: &str,
        source: &str,
        kind: PermissionKind,
        agent: bool,
    ) -> RequestOutcome {
        if agent || self.closing_tabs.contains(tab_id) {
            return RequestOutcome::Deny;
        }
        let Some(origin) = site_origin(source) else {
            return RequestOutcome::Deny;
        };
        if self
            .active_origin
            .get(tab_id)
            .is_some_and(|active| active != &origin)
        {
            return RequestOutcome::Deny;
        }
        match self.saved.get(&(origin.clone(), kind)) {
            Some(Decision::Allow) => return RequestOutcome::Allow,
            Some(Decision::Deny) => return RequestOutcome::Deny,
            None => {}
        }
        if let Some(prompt) = self
            .pending
            .values()
            .find(|prompt| {
                prompt.tab_id == tab_id && prompt.origin == origin && prompt.kind == kind
            })
            .cloned()
        {
            let waiters = self.waiters.entry(prompt.id).or_insert(1);
            if *waiters >= MAX_WAITERS_PER_PERMISSION {
                return RequestOutcome::Deny;
            }
            *waiters += 1;
            return RequestOutcome::Prompt(prompt);
        }
        if self.pending.len() >= MAX_PENDING_PERMISSIONS || self.saved.len() >= MAX_SITE_PERMISSIONS
        {
            return RequestOutcome::Deny;
        }
        let Some(id) = self.next_id.checked_add(1) else {
            return RequestOutcome::Deny;
        };
        self.next_id = id;
        let prompt = PermissionPrompt {
            id,
            tab_id: tab_id.to_owned(),
            origin,
            kind,
        };
        self.pending.insert(id, prompt.clone());
        self.waiters.insert(id, 1);
        RequestOutcome::Prompt(prompt)
    }

    pub fn resolve(&mut self, id: u64, tab_id: &str, decision: Decision) -> bool {
        let Some(prompt) = self.pending.get(&id) else {
            return false;
        };
        if prompt.tab_id != tab_id {
            return false;
        }
        if self
            .active_origin
            .get(tab_id)
            .is_some_and(|active| active != &prompt.origin)
        {
            return false;
        }
        let (origin, kind) = (prompt.origin.clone(), prompt.kind);
        if self.save(origin, kind, decision).is_err() {
            return false;
        }
        self.pending.remove(&id);
        self.waiters.remove(&id);
        true
    }

    pub fn resolve_site(
        &mut self,
        id: u64,
        tab_id: &str,
        decision: Decision,
    ) -> Option<Vec<(u64, String)>> {
        let prompt = self.pending.get(&id)?;
        let (origin, kind) = (prompt.origin.clone(), prompt.kind);
        self.resolve(id, tab_id, decision)
            .then(|| self.settled_by_saved(&origin, kind))
    }

    fn save(
        &mut self,
        origin: String,
        kind: PermissionKind,
        decision: Decision,
    ) -> Result<(), SitePermissionError> {
        if let Some(store) = &self.store {
            store.put(&origin, kind, decision)?;
        } else if self.saved.len() >= MAX_SITE_PERMISSIONS
            && !self.saved.contains_key(&(origin.clone(), kind))
        {
            return Err(SitePermissionError::LimitReached(MAX_SITE_PERMISSIONS));
        }
        self.saved.insert((origin, kind), decision);
        Ok(())
    }

    pub fn set(
        &mut self,
        origin: &str,
        kind: PermissionKind,
        decision: Decision,
    ) -> Result<Decision, SitePermissionError> {
        let origin = canonical_origin(origin)?;
        let Some(previous) = self.saved.get(&(origin.clone(), kind)).copied() else {
            return Err(SitePermissionError::NotFound);
        };
        self.save(origin, kind, decision)?;
        Ok(previous)
    }

    pub fn reset(
        &mut self,
        origin: &str,
        kind: PermissionKind,
    ) -> Result<Option<Decision>, SitePermissionError> {
        let origin = canonical_origin(origin)?;
        let key = (origin, kind);
        if !self.saved.contains_key(&key) {
            return Ok(None);
        }
        if let Some(store) = &self.store {
            store.delete(&key.0, kind)?;
        }
        Ok(self.saved.remove(&key))
    }

    pub fn reset_all(&mut self) -> Result<BTreeSet<String>, SitePermissionError> {
        if let Some(store) = &self.store {
            store.clear()?;
        }
        Ok(std::mem::take(&mut self.saved)
            .into_iter()
            .filter(|(_, decision)| *decision == Decision::Allow)
            .map(|((origin, _), _)| origin)
            .collect())
    }

    pub(crate) fn settled_by_saved(
        &self,
        origin: &str,
        kind: PermissionKind,
    ) -> Vec<(u64, String)> {
        if !self.saved.contains_key(&(origin.to_owned(), kind)) {
            return Vec::new();
        }
        self.pending
            .values()
            .filter(|prompt| prompt.origin == origin && prompt.kind == kind)
            .map(|prompt| (prompt.id, prompt.tab_id.clone()))
            .collect()
    }

    pub fn cancel(&mut self, id: u64) -> bool {
        self.waiters.remove(&id);
        self.pending.remove(&id).is_some()
    }

    pub fn remove_waiter(&mut self, id: u64) {
        if let Some(waiters) = self.waiters.get_mut(&id)
            && *waiters > 1
        {
            *waiters -= 1;
            return;
        }
        self.cancel(id);
    }

    pub fn navigation_to(&mut self, tab_id: &str, source: &str) -> Vec<u64> {
        let origin = admit_url(source)
            .ok()
            .map(|url| url.origin().ascii_serialization());
        self.set_origin(tab_id, origin)
    }

    pub fn navigation_settled(&mut self, tab_id: &str, source: Option<&str>) -> Vec<u64> {
        let origin = source
            .and_then(|source| admit_url(source).ok())
            .map(|url| url.origin().ascii_serialization());
        self.set_origin(tab_id, origin)
    }

    fn set_origin(&mut self, tab_id: &str, origin: Option<String>) -> Vec<u64> {
        if let Some(origin) = &origin {
            self.active_origin.insert(tab_id.to_owned(), origin.clone());
        } else {
            self.active_origin.remove(tab_id);
        }
        self.pending
            .iter()
            .filter_map(|(id, prompt)| {
                (prompt.tab_id == tab_id && origin.as_deref() != Some(prompt.origin.as_str()))
                    .then_some(*id)
            })
            .collect()
    }

    pub fn mark_stale<'a>(&mut self, tabs: impl IntoIterator<Item = &'a str>) {
        for tab in tabs {
            self.stale_tabs.insert(tab.to_owned(), None);
        }
    }

    pub fn navigation_started(&mut self, tab_id: &str, navigation_id: u64) {
        if let Some(after) = self.stale_tabs.get_mut(tab_id) {
            *after = Some(navigation_id);
        }
    }

    pub fn document_committed(&mut self, tab_id: &str, navigation_id: u64) -> bool {
        let replaced = self.stale_tabs.get(tab_id) == Some(&Some(navigation_id));
        if replaced {
            self.stale_tabs.remove(tab_id);
        }
        replaced
    }

    pub fn is_stale(&self, tab_id: &str) -> bool {
        self.stale_tabs.contains_key(tab_id)
    }

    pub fn stale_tabs(&self) -> BTreeSet<String> {
        self.stale_tabs.keys().cloned().collect()
    }

    pub fn cancel_tab(&mut self, tab_id: &str) -> Vec<u64> {
        self.closing_tabs.insert(tab_id.to_owned());
        self.active_origin.remove(tab_id);
        let ids = self
            .pending
            .iter()
            .filter(|(_, prompt)| prompt.tab_id == tab_id)
            .map(|(id, _)| *id)
            .collect::<Vec<_>>();
        for id in &ids {
            self.pending.remove(id);
            self.waiters.remove(id);
        }
        ids
    }

    pub fn finish_close(&mut self, tab_id: &str) {
        self.closing_tabs.remove(tab_id);
        self.stale_tabs.remove(tab_id);
    }

    pub fn pending(&self, tab_id: &str) -> Vec<PermissionPrompt> {
        self.pending
            .values()
            .filter(|prompt| prompt.tab_id == tab_id)
            .cloned()
            .collect()
    }

    pub fn decisions_for(&self, origin: &str) -> Vec<PermissionDecisionView> {
        self.saved
            .range((origin.to_owned(), PermissionKind::Camera)..)
            .take_while(|((saved, _), _)| saved == origin)
            .map(view)
            .collect()
    }

    pub fn decisions(&self) -> Vec<PermissionDecisionView> {
        self.saved.iter().map(view).collect()
    }
}

fn view(
    ((origin, kind), decision): (&(String, PermissionKind), &Decision),
) -> PermissionDecisionView {
    PermissionDecisionView {
        origin: origin.clone(),
        kind: *kind,
        decision: *decision,
    }
}

fn canonical_origin(origin: &str) -> Result<String, SitePermissionError> {
    match site_origin(origin) {
        Some(admitted) if admitted == origin => Ok(admitted),
        _ => Err(SitePermissionError::InvalidOrigin),
    }
}

#[cfg(test)]
#[path = "site_permissions/tests.rs"]
mod tests;
