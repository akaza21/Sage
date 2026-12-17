use std::time::{Duration, Instant};

use super::TabNavigation;
use crate::{browsing_history::BrowsingHistory, favicon::admitted_data_url};
use sage_core::browser_url::admit_url;

const HISTORY_TITLE_COALESCE: Duration = Duration::from_secs(2);

impl TabNavigation {
    pub fn has_pending_title(&self) -> bool {
        self.pending_history_title.is_some()
    }

    pub fn flush_pending_title(&mut self, label: &str, browsing_history: &BrowsingHistory) {
        if let Some(title) = self.pending_history_title.take()
            && self.visited_url.is_some()
        {
            browsing_history.record_title(label, &title);
            self.last_title_written_at = Some(Instant::now());
        }
    }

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
        self.flush_pending_title(label, browsing_history);
        let previous = std::mem::replace(&mut self.committed_url, url.map(str::to_owned));
        if previous.as_deref() != url {
            self.title = None;
            self.last_title_written_at = None;
        }
        if let Some(url) = url
            && visit
            && (previous.as_deref() != Some(url) || self.visited_url.as_deref() != Some(url))
        {
            let queued = browsing_history.record_visit(label, url, None);
            self.visited_url = queued.then(|| url.to_owned());
            self.last_title_written_at = None;
        }
        self.loading = false;
        self.revision = self.revision.wrapping_add(1);
        self.document_revision = self.document_revision.wrapping_add(1);
        true
    }

    /// Updates committed URL and history distinguishing real cross-document navigations from
    /// same-document SPA `history.pushState` / `#fragment` updates (`P3-3`, `W55-P2-4`).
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
        if self.loading
            || self.last_error.is_some()
            || self.committed_url.is_none()
            || self.committed_url.as_deref() == Some(url)
        {
            return false;
        }
        self.flush_pending_title(label, browsing_history);
        self.title = None;
        self.last_title_written_at = None;
        if !same_document {
            let queued = browsing_history.record_visit(label, url, None);
            self.visited_url = queued.then(|| url.to_owned());
        } else {
            record_same_document(browsing_history, label, self, url);
        }
        self.committed_url = Some(url.to_owned());
        self.loading = false;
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
        // W55-P2-4: rate-bound & coalesce history title updates so rapid churn never floods the
        // queue, while late titles and SPA routes still converge to the final document title.
        if let Some(title) = &title
            && self.visited_url.as_deref() == Some(url)
        {
            let due = self
                .last_title_written_at
                .is_none_or(|at| at.elapsed() >= HISTORY_TITLE_COALESCE);
            if due {
                browsing_history.record_title(label, title);
                self.last_title_written_at = Some(Instant::now());
                self.pending_history_title = None;
            } else {
                self.pending_history_title = Some(title.clone());
            }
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
