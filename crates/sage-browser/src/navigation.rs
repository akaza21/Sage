pub(crate) mod commit;
pub(crate) mod outcome;
pub(crate) mod settle;

use crate::history::BrowserHistory;
pub(crate) use settle::NavigationEvidence;

pub struct TabNavigation {
    pub loading: bool,
    pub title: Option<String>,
    pub favicon: Option<String>,
    pub navigation_id: Option<u64>,
    pub revision: u64,
    pub document_revision: u64,
    pub committed_url: Option<String>,
    pub visited_url: Option<String>,
    pub history: BrowserHistory,
    pub fallback_url: Option<String>,
    pub last_error: Option<&'static str>,
    pub(crate) evidence: NavigationEvidence,
}

impl TabNavigation {
    pub fn new(loading: bool) -> Self {
        Self {
            loading,
            title: None,
            favicon: None,
            navigation_id: None,
            revision: 0,
            document_revision: 0,
            committed_url: None,
            visited_url: None,
            history: BrowserHistory::default(),
            fallback_url: None,
            last_error: None,
            evidence: NavigationEvidence::default(),
        }
    }

    pub fn start(&mut self, navigation_id: u64, url: &str) -> bool {
        if self
            .navigation_id
            .is_some_and(|current| navigation_id <= current)
        {
            return false;
        }
        self.begin_evidence(navigation_id);
        self.navigation_id = Some(navigation_id);
        self.history.start(navigation_id, url);
        self.loading = true;
        self.title = None;
        self.favicon = None;
        self.last_error = None;
        self.revision = self.revision.wrapping_add(1);
        self.document_revision = self.document_revision.wrapping_add(1);
        true
    }

    pub fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}
