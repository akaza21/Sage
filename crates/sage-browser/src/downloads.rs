use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::Serialize;

pub(crate) use crate::error::DownloadError;
use crate::redact::reorders_text;
use sage_core::browser_url::admit_url;

pub(crate) mod folder;
pub(crate) mod io;
#[cfg(windows)]
mod placeholder;
pub(crate) mod staging;
pub(crate) mod worker;

pub const MAX_DOWNLOADS: usize = 16;
pub const MAX_ACTIVE_DOWNLOADS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NavigationProvenance {
    User,
    Agent,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadView {
    pub tab_id: String,
    pub id: u64,
    pub source: String,
    pub file_name: String,
    pub state: &'static str,
    pub received_bytes: u64,
    pub total_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Default)]
pub struct DownloadRegistry {
    last_id: u64,
    provenance: BTreeMap<String, NavigationProvenance>,
    pending_user_navigation: BTreeMap<String, PendingUserNavigation>,
    pub entries: BTreeMap<u64, DownloadView>,
    pub destinations: BTreeMap<u64, PathBuf>,
}

struct PendingUserNavigation {
    url: String,
    navigation_id: Option<u64>,
}

impl DownloadRegistry {
    pub fn set_provenance(&mut self, tab_id: &str, provenance: NavigationProvenance) {
        if provenance == NavigationProvenance::Agent {
            self.pending_user_navigation.remove(tab_id);
        }
        self.provenance.insert(tab_id.to_owned(), provenance);
    }

    pub fn is_agent(&self, tab_id: &str) -> bool {
        self.provenance.get(tab_id) == Some(&NavigationProvenance::Agent)
    }

    pub fn request_user_navigation(&mut self, tab_id: &str, url: &str) {
        self.pending_user_navigation.insert(
            tab_id.to_owned(),
            PendingUserNavigation {
                url: url.to_owned(),
                navigation_id: None,
            },
        );
    }

    pub fn start_user_navigation(&mut self, tab_id: &str, id: u64, url: &str) {
        if let Some(pending) = self.pending_user_navigation.get_mut(tab_id)
            && pending.url == url
        {
            pending.navigation_id = Some(id);
        }
    }

    pub fn finish_user_navigation(&mut self, tab_id: &str, id: u64, success: bool) {
        let pending = self.pending_user_navigation.get(tab_id);
        if pending.is_none_or(|pending| pending.navigation_id != Some(id)) {
            return;
        }
        self.pending_user_navigation.remove(tab_id);
        if success {
            self.set_provenance(tab_id, NavigationProvenance::User);
        }
    }

    pub fn begin(
        &mut self,
        tab_id: &str,
        source: &str,
        file_name: &str,
    ) -> Result<u64, DownloadError> {
        use DownloadError::Rejected as R;
        if self.provenance.get(tab_id) != Some(&NavigationProvenance::User) {
            return Err(R("agent download denied"));
        }
        let source = if source.trim().is_empty() {
            String::new()
        } else {
            admit_url(source).map_err(R)?.origin().ascii_serialization()
        };
        let file_name = admitted_file_name(file_name).ok_or(R("invalid download name"))?;
        if self.entries.values().filter(|e| is_active(e.state)).count() >= MAX_ACTIVE_DOWNLOADS {
            return Err(R("browser download limit reached"));
        }
        let id = self
            .last_id
            .checked_add(1)
            .ok_or(R("browser download IDs exhausted"))?;
        self.last_id = id;
        self.entries.insert(
            id,
            DownloadView {
                tab_id: tab_id.to_owned(),
                id,
                source,
                file_name,
                state: "choosingDestination",
                received_bytes: 0,
                total_bytes: None,
                error: None,
            },
        );
        while self.entries.len() > MAX_DOWNLOADS {
            let Some(oldest) = self.finished().next() else {
                break;
            };
            self.remove_finished(oldest);
        }
        Ok(id)
    }

    pub fn views(&self, tab_id: &str) -> Vec<DownloadView> {
        self.entries
            .values()
            .filter(|entry| entry.tab_id == tab_id)
            .cloned()
            .collect()
    }

    pub fn has_active_downloads_for_tab(&self, tab_id: &str) -> bool {
        self.entries
            .values()
            .any(|entry| entry.tab_id == tab_id && is_active(entry.state))
    }

    pub fn active_download_count_for_tab(&self, tab_id: &str) -> usize {
        self.entries
            .values()
            .filter(|entry| entry.tab_id == tab_id && is_active(entry.state))
            .count()
    }

    pub fn has_any_active_downloads(&self) -> bool {
        self.entries.values().any(|entry| is_active(entry.state))
    }

    fn entry(
        &mut self,
        id: u64,
        admits: impl FnOnce(&DownloadView) -> bool,
    ) -> Option<&mut DownloadView> {
        self.entries.get_mut(&id).filter(|entry| admits(entry))
    }

    pub fn record_destination(&mut self, id: u64, path: PathBuf) -> bool {
        let choosing = |entry: &DownloadView| entry.state == "choosingDestination";
        if !path.is_absolute() || path.file_name().is_none() || self.entry(id, choosing).is_none() {
            return false;
        }
        self.saved_as(id, &path);
        self.destinations.insert(id, path);
        true
    }

    pub fn saved_as(&mut self, id: u64, path: &Path) -> bool {
        let name = path.file_name().and_then(|name| name.to_str());
        let Some(name) = name.and_then(admitted_file_name) else {
            return false;
        };
        self.entry(id, |entry| entry.file_name != name)
            .map(|entry| entry.file_name = name)
            .is_some()
    }

    pub fn destination_chosen(&mut self, id: u64) -> bool {
        self.destinations.contains_key(&id)
            && self
                .entry(id, |entry| entry.state == "choosingDestination")
                .map(|entry| entry.state = "downloading")
                .is_some()
    }

    pub fn folder_for_completed(&self, tab_id: &str, id: u64) -> Option<PathBuf> {
        let entry = self.entries.get(&id)?;
        if entry.tab_id != tab_id || entry.state != "completed" {
            return None;
        }
        self.destinations.get(&id)?.parent().map(PathBuf::from)
    }

    pub fn progress(&mut self, id: u64, received_bytes: u64, total_bytes: Option<u64>) -> bool {
        self.entry(id, |entry| entry.state == "downloading")
            .map(|entry| {
                entry.received_bytes = received_bytes;
                entry.total_bytes = total_bytes;
            })
            .is_some()
    }

    pub fn settle(&mut self, id: u64, state: &'static str) -> bool {
        let Some(entry) = self.entry(id, |entry| match state {
            "completed" | "error" => is_active(entry.state),
            "interrupted" | "canceled" => is_cancelable(entry.state),
            _ => false,
        }) else {
            return false;
        };
        entry.state = state;
        if state != "completed" {
            self.destinations.remove(&id);
        }
        true
    }

    pub fn cancel_tab(&mut self, tab_id: &str) -> Vec<u64> {
        self.provenance.remove(tab_id);
        self.pending_user_navigation.remove(tab_id);
        let mut ids: Vec<u64> = self.entries.keys().copied().collect();
        ids.retain(|id| self.cancel(tab_id, *id));
        ids
    }

    pub fn cancel(&mut self, tab_id: &str, id: u64) -> bool {
        self.entry(id, |entry| entry.tab_id == tab_id).is_some() && self.settle(id, "canceled")
    }

    fn finished(&self) -> impl Iterator<Item = u64> {
        self.entries
            .values()
            .filter(|entry| !is_active(entry.state))
            .map(|entry| entry.id)
    }

    pub fn remove_finished(&mut self, id: u64) -> bool {
        if self.entry(id, |entry| !is_active(entry.state)).is_none() {
            return false;
        }
        self.entries.remove(&id);
        self.destinations.remove(&id);
        true
    }

    pub fn clear_finished(&mut self) -> Vec<u64> {
        let ids: Vec<u64> = self.finished().collect();
        for id in &ids {
            self.remove_finished(*id);
        }
        ids
    }
}

fn admitted_file_name(name: &str) -> Option<String> {
    let name = name
        .chars()
        .filter(|character| !reorders_text(*character))
        .collect::<String>();
    (!name.is_empty()
        && name.len() <= 255
        && !name
            .chars()
            .any(|character| character.is_control() || matches!(character, '/' | '\\' | ':')))
    .then_some(name)
}

fn is_active(state: &str) -> bool {
    is_cancelable(state) || state == "publishing"
}

fn is_cancelable(state: &str) -> bool {
    matches!(state, "choosingDestination" | "downloading")
}

#[cfg(test)]
mod tests;
