use super::TabNavigation;
use crate::{
    browsing_history::BrowsingHistory, favicon::admitted_data_url, history::HistoryFinish,
};
use sage_core::browser_url::admit_url;

impl TabNavigation {
    pub fn finish(
        &mut self,
        label: &str,
        navigation_id: u64,
        url: Option<&str>,
        browsing_history: &BrowsingHistory,
    ) -> bool {
        self.commit(label, navigation_id, url, true, browsing_history)
    }

    pub fn commit(
        &mut self,
        label: &str,
        navigation_id: u64,
        url: Option<&str>,
        visit: bool,
        browsing_history: &BrowsingHistory,
    ) -> bool {
        if self.navigation_id != Some(navigation_id) || !self.loading {
            return false;
        }
        if url.is_some_and(|url| admit_url(url).is_err()) {
            return false;
        }
        let outcome = self.history.finish(navigation_id, url);
        let traversed = matches!(outcome, HistoryFinish::Traversed);
        self.fallback_url = match outcome {
            HistoryFinish::Retry(retry) => Some(retry),
            HistoryFinish::NewVisit | HistoryFinish::Traversed => None,
        };
        if self.history.take_failure() {
            self.last_error = Some("Back or Forward could not reach the saved page");
            self.loading = false;
        } else if self.fallback_url.is_none() {
            let previous = std::mem::replace(&mut self.committed_url, url.map(str::to_owned));
            if previous.as_deref() != url {
                self.title = None;
            }
            if let Some(url) = url
                && visit
                && !traversed
                && (previous.as_deref() != Some(url) || self.visited_url.as_deref() != Some(url))
            {
                let queued = browsing_history.record_visit(label, url, None);
                self.visited_url = queued.then(|| url.to_owned());
            }
            self.loading = false;
        }
        self.revision = self.revision.wrapping_add(1);
        self.document_revision = self.document_revision.wrapping_add(1);
        true
    }

    pub fn source_changed(
        &mut self,
        label: &str,
        url: &str,
        browsing_history: &BrowsingHistory,
    ) -> bool {
        let prev_doc = self
            .committed_url
            .as_deref()
            .and_then(|u| u.split('#').next());
        let same_document = prev_doc == url.split('#').next();
        self.source_changed_with_kind(label, url, same_document, browsing_history)
    }

    /// Updates committed URL and history distinguishing real cross-document navigations from
    /// same-document SPA `history.pushState` / `#fragment` updates (`P3-3`).
    pub fn source_changed_with_kind(
        &mut self,
        label: &str,
        url: &str,
        same_document: bool,
        browsing_history: &BrowsingHistory,
    ) -> bool {
        if admit_url(url).is_err() {
            return false;
        }
        if (self.loading && !self.history.pending_target_is(url))
            || self.last_error.is_some()
            || self.committed_url.is_none()
            || self.committed_url.as_deref() == Some(url)
        {
            return false;
        }
        let outcome = self.history.same_document(url);
        let traversed = matches!(outcome, HistoryFinish::Traversed);
        self.fallback_url = match outcome {
            HistoryFinish::Retry(retry) => Some(retry),
            HistoryFinish::NewVisit | HistoryFinish::Traversed => None,
        };
        if self.history.take_failure() {
            self.last_error = Some("Back or Forward could not reach the saved page");
            self.loading = false;
        } else if self.fallback_url.is_none() {
            let cross_doc = !same_document;
            if cross_doc {
                self.title = None;
            }
            if !traversed {
                if cross_doc {
                    let queued = browsing_history.record_visit(label, url, None);
                    self.visited_url = queued.then(|| url.to_owned());
                } else {
                    record_same_document(browsing_history, label, self, url);
                }
            } else if self.visited_url.is_some() && self.visited_url == self.committed_url {
                let queued = if cross_doc {
                    browsing_history.record_visit(label, url, None)
                } else {
                    browsing_history.record_same_document(label, url, self.title.as_deref())
                };
                self.visited_url = queued.then(|| url.to_owned());
            }
            self.committed_url = Some(url.to_owned());
            self.loading = false;
        } else {
            self.loading = true;
        }
        self.revision = self.revision.wrapping_add(1);
        self.document_revision = self.document_revision.wrapping_add(1);
        true
    }

    pub fn set_document_title(
        &mut self,
        label: &str,
        url: &str,
        raw: &str,
        browsing_history: &BrowsingHistory,
    ) -> bool {
        if self.loading || self.last_error.is_some() || self.committed_url.as_deref() != Some(url) {
            return false;
        }
        let title = sanitize_document_title(raw);
        if self.title == title {
            return false;
        }
        if let Some(title) = &title
            && self.visited_url.as_deref() == Some(url)
        {
            browsing_history.record_title(label, title);
        }
        self.title = title;
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn set_favicon_png(&mut self, url: &str, navigation_id: u64, bytes: Option<&[u8]>) -> bool {
        let favicon = match bytes {
            Some(bytes) => match admitted_data_url(bytes) {
                Some(data_url) => Some(data_url),
                None => return false,
            },
            None => None,
        };
        if self.loading
            || self.last_error.is_some()
            || self.committed_url.as_deref() != Some(url)
            || self.navigation_id != Some(navigation_id)
            || self.favicon == favicon
        {
            return false;
        }
        self.favicon = favicon;
        self.revision = self.revision.wrapping_add(1);
        true
    }
}

pub(crate) fn sanitize_document_title(raw: &str) -> Option<String> {
    let title = raw
        .chars()
        .take(256)
        .filter(|character| {
            !matches!(
                character,
                '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
            )
        })
        .map(|character| if character.is_control() { ' ' } else { character })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(80)
        .collect::<String>();
    if title.is_empty() { None } else { Some(title) }
}

pub(crate) fn record_same_document(
    history: &BrowsingHistory,
    label: &str,
    tab: &mut TabNavigation,
    url: &str,
) {
    let title = tab.title.as_deref();
    let queued = if tab.visited_url.is_some() && tab.visited_url == tab.committed_url {
        history.record_same_document(label, url, title)
    } else {
        history.record_visit(label, url, title)
    };
    tab.visited_url = queued.then(|| url.to_owned());
}
