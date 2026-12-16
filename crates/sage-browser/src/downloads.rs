use std::{collections::BTreeMap, path::PathBuf};

use serde::Serialize;

pub(crate) use crate::error::DownloadError;
use sage_core::browser_url::admit_url;

pub(crate) mod close;
pub(crate) mod folder;
pub(crate) mod io;
pub(crate) mod placeholder;
pub(crate) mod reservation;
pub(crate) mod staging;
pub(crate) mod worker;
#[cfg(test)]
pub(crate) use close::cancel_after_native;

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

pub struct DownloadRegistry {
    next_id: u64,
    provenance: BTreeMap<String, NavigationProvenance>,
    agent_generation: BTreeMap<String, u64>,
    pending_user_navigation: BTreeMap<String, PendingUserNavigation>,
    pub entries: BTreeMap<u64, DownloadView>,
    pub destinations: BTreeMap<u64, PathBuf>,
}

struct PendingUserNavigation {
    url: String,
    navigation_id: Option<u64>,
    agent_generation: u64,
}

impl Default for DownloadRegistry {
    fn default() -> Self {
        Self {
            next_id: 1,
            provenance: BTreeMap::new(),
            agent_generation: BTreeMap::new(),
            pending_user_navigation: BTreeMap::new(),
            entries: BTreeMap::new(),
            destinations: BTreeMap::new(),
        }
    }
}

impl DownloadRegistry {
    pub fn set_provenance(&mut self, tab_id: &str, provenance: NavigationProvenance) {
        if provenance == NavigationProvenance::Agent {
            let generation = self.agent_generation.entry(tab_id.to_owned()).or_default();
            *generation = generation.saturating_add(1);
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
                agent_generation: *self.agent_generation.get(tab_id).unwrap_or(&0),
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
        if !self
            .pending_user_navigation
            .get(tab_id)
            .is_some_and(|pending| pending.navigation_id == Some(id))
        {
            return;
        }
        let pending = self
            .pending_user_navigation
            .remove(tab_id)
            .expect("checked pending user navigation");
        if success && pending.agent_generation == *self.agent_generation.get(tab_id).unwrap_or(&0) {
            self.provenance
                .insert(tab_id.to_owned(), NavigationProvenance::User);
        }
    }

    pub fn cancel_user_navigation(&mut self, tab_id: &str) {
        self.pending_user_navigation.remove(tab_id);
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
        let id = self.next_id;
        self.next_id = id
            .checked_add(1)
            .ok_or(R("browser download IDs exhausted"))?;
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
            let oldest_finished = self
                .entries
                .iter()
                .find(|(_, entry)| !is_active(entry.state))
                .map(|(id, _)| *id);
            if let Some(id) = oldest_finished {
                self.entries.remove(&id);
                self.destinations.remove(&id);
            } else {
                break;
            }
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

    pub fn record_destination(&mut self, id: u64, path: PathBuf) -> bool {
        if !path.is_absolute() || path.file_name().is_none() {
            return false;
        }
        if !self
            .entries
            .get(&id)
            .is_some_and(|entry| entry.state == "choosingDestination")
        {
            return false;
        }
        self.saved_as(id, &path);
        self.destinations.insert(id, path);
        true
    }

    pub fn saved_as(&mut self, id: u64, path: &std::path::Path) -> bool {
        let Some(name) = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(admitted_file_name)
        else {
            return false;
        };
        let Some(entry) = self.entries.get_mut(&id) else {
            return false;
        };
        if entry.file_name == name {
            return false;
        }
        entry.file_name = name;
        true
    }

    pub fn destination_chosen(&mut self, id: u64) -> bool {
        if !self.destinations.contains_key(&id) {
            return false;
        }
        let Some(entry) = self.entries.get_mut(&id) else {
            return false;
        };
        if entry.state != "choosingDestination" {
            return false;
        }
        entry.state = "downloading";
        true
    }

    pub fn folder_for_completed(&self, tab_id: &str, id: u64) -> Option<PathBuf> {
        let entry = self.entries.get(&id)?;
        if entry.tab_id != tab_id || entry.state != "completed" {
            return None;
        }
        self.destinations.get(&id)?.parent().map(PathBuf::from)
    }

    pub fn progress(&mut self, id: u64, received_bytes: u64, total_bytes: Option<u64>) -> bool {
        let Some(entry) = self.entries.get_mut(&id) else {
            return false;
        };
        if entry.state != "downloading" {
            return false;
        }
        entry.received_bytes = received_bytes;
        entry.total_bytes = total_bytes;
        true
    }

    pub fn settle(&mut self, id: u64, state: &'static str) -> bool {
        if !matches!(state, "completed" | "interrupted" | "canceled" | "error") {
            return false;
        }
        let Some(entry) = self.entries.get_mut(&id) else {
            return false;
        };
        if !is_active(entry.state)
            || (entry.state == "publishing" && !matches!(state, "completed" | "error"))
        {
            return false;
        }
        entry.state = state;
        if state != "completed" {
            self.destinations.remove(&id);
        }
        true
    }

    pub fn forget_tab(&mut self, tab_id: &str) {
        self.provenance.remove(tab_id);
        self.agent_generation.remove(tab_id);
        self.pending_user_navigation.remove(tab_id);
    }

    pub fn cancel_tab(&mut self, tab_id: &str) -> Vec<u64> {
        self.provenance.remove(tab_id);
        self.agent_generation.remove(tab_id);
        self.pending_user_navigation.remove(tab_id);
        let ids = self
            .entries
            .iter_mut()
            .filter_map(|(id, entry)| {
                if entry.tab_id == tab_id && is_cancelable(entry.state) {
                    entry.state = "canceled";
                    Some(*id)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        for id in &ids {
            self.destinations.remove(id);
        }
        ids
    }

    pub fn cancel(&mut self, tab_id: &str, id: u64) -> bool {
        let Some(entry) = self.entries.get_mut(&id) else {
            return false;
        };
        if entry.tab_id != tab_id || !is_cancelable(entry.state) {
            return false;
        }
        entry.state = "canceled";
        self.destinations.remove(&id);
        true
    }

    pub fn remove_finished(&mut self, id: u64) -> bool {
        let Some(entry) = self.entries.get(&id) else {
            return false;
        };
        if is_active(entry.state) {
            return false;
        }
        self.entries.remove(&id);
        self.destinations.remove(&id);
        true
    }

    pub fn clear_finished(&mut self) -> Vec<u64> {
        let ids: Vec<u64> = self
            .entries
            .iter()
            .filter_map(|(id, entry)| (!is_active(entry.state)).then_some(*id))
            .collect();
        for id in &ids {
            self.entries.remove(id);
            self.destinations.remove(id);
        }
        ids
    }
}

fn admitted_file_name(name: &str) -> Option<String> {
    let name = name
        .chars()
        .filter(|character| {
            !matches!(character, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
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
