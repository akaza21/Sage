use std::time::{Duration, Instant};

use super::TabNavigation;
use crate::{browsing_history::BrowsingHistory, favicon::admitted_data_url, redact::reorders_text};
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

    fn visit(&mut self, label: &str, url: &str, browsing_history: &BrowsingHistory) {
        let queued = browsing_history.record_visit(label, url, None);
        self.visited_url = queued.then(|| url.to_owned());
        self.last_title_written_at = None;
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
            self.visit(label, url, browsing_history);
        }
        self.loading = false;
        self.document_changed();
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
        if admit_url(url).is_err()
            || self.loading
            || self.last_error.is_some()
            || self
                .committed_url
                .as_deref()
                .is_none_or(|committed| committed == url)
        {
            return false;
        }
        self.flush_pending_title(label, browsing_history);
        self.title = None;
        self.last_title_written_at = None;
        if !same_document {
            self.visit(label, url, browsing_history);
        } else {
            record_same_document(browsing_history, label, self, url);
        }
        self.committed_url = Some(url.to_owned());
        self.document_changed();
        true
    }

    pub fn set_document_title(
        &mut self,
        label: &str,
        url: &str,
        raw: &str,
        browsing_history: &BrowsingHistory,
    ) -> bool {
        if !self.shows(url) {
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
        self.bump_revision();
        true
    }

    pub fn set_favicon_png(&mut self, url: &str, navigation_id: u64, bytes: Option<&[u8]>) -> bool {
        let favicon = bytes.and_then(admitted_data_url);
        if favicon.is_none() && bytes.is_some()
            || !self.shows(url)
            || self.navigation_id != Some(navigation_id)
            || self.favicon == favicon
        {
            return false;
        }
        self.favicon = favicon;
        self.bump_revision();
        true
    }
}

pub(crate) fn sanitize_document_title(raw: &str) -> Option<String> {
    let title = raw
        .chars()
        .take(256)
        .filter(|character| !reorders_text(*character))
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(80)
        .collect::<String>();
    (!title.is_empty()).then_some(title)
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
