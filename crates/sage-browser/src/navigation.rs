pub(crate) mod commit;
pub(crate) mod outcome;
pub(crate) mod settle;

pub(crate) use crate::error::NavigationError;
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

    pub fn restored(
        loading: bool,
        title: Option<String>,
        favicon: Option<String>,
        revision: u64,
        document_revision: u64,
        committed_url: Option<String>,
        history: BrowserHistory,
    ) -> Self {
        Self {
            loading,
            title,
            favicon,
            navigation_id: None,
            revision,
            document_revision,
            committed_url,
            visited_url: None,
            history,
            fallback_url: None,
            last_error: None,
            evidence: NavigationEvidence::default(),
        }
    }

    pub fn openable_url(&self) -> Result<String, NavigationError> {
        use NavigationError::Unavailable as U;
        if self.loading {
            return Err(U("browser page is still loading"));
        }
        if self.last_error.is_some() {
            return Err(U("browser page navigation failed"));
        }
        self.committed_url
            .clone()
            .ok_or(U("browser page has no committed URL"))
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

    pub fn traverse(&mut self, direction: i8) -> Result<String, NavigationError> {
        if self.loading {
            return Err(NavigationError::Busy);
        }
        self.history.traverse(direction)
    }

    pub fn cancel_traversal(&mut self) {
        self.history.cancel_traversal();
    }

    pub fn native_history_aligned(&self) -> bool {
        self.history.native_aligned()
    }

    pub fn mark_native_history_diverged(&mut self) {
        self.history.mark_native_diverged();
    }

    pub fn take_fallback(&mut self) -> Option<String> {
        self.fallback_url.take()
    }

    pub fn abort_fallback(&mut self) {
        self.history.cancel_traversal();
        self.loading = false;
        self.last_error = Some("Back or Forward could not reach the saved page");
        self.revision = self.revision.wrapping_add(1);
        self.document_revision = self.document_revision.wrapping_add(1);
    }

    pub fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }
}

#[cfg(test)]
mod tests;
