use std::collections::VecDeque;

use super::{
    TabNavigation,
    commit::record_same_document,
    outcome::{Commit, Completion, Outcome, Settled, classify, failure_reason},
};
use crate::browsing_history::BrowsingHistory;
use sage_core::browser_url::admit_url;

const MAX_TRACE: usize = 16;

struct PageRestore {
    title: Option<String>,
    favicon: Option<String>,
    error: Option<&'static str>,
}

#[derive(Default)]
pub(crate) struct NavigationEvidence {
    restore: Option<PageRestore>,
    commit: Option<Commit>,
    page_changed: Option<Commit>,
    shown_failure: Option<String>,
    trace: VecDeque<String>,
}

impl NavigationEvidence {
    fn record(&mut self, event: String) {
        if self.trace.len() == MAX_TRACE {
            self.trace.pop_front();
        }
        self.trace.push_back(event);
    }
}

impl TabNavigation {
    pub(crate) fn begin_evidence(&mut self, id: u64) {
        let page_changed = if self.loading {
            self.evidence.commit.or(self.evidence.page_changed)
        } else {
            None
        };
        let restore = if self.loading {
            self.evidence
                .restore
                .take()
                .filter(|_| page_changed.is_none())
        } else {
            Some(PageRestore {
                title: self.title.clone(),
                favicon: self.favicon.clone(),
                error: self.last_error,
            })
        };
        self.evidence = NavigationEvidence {
            restore,
            page_changed,
            shown_failure: self.evidence.shown_failure.take(),
            trace: std::mem::take(&mut self.evidence.trace),
            ..NavigationEvidence::default()
        };
        self.evidence.record(format!(
            "start {id}{}",
            if self.loading { " superseding" } else { "" }
        ));
    }

    pub fn note_content_loading(&mut self, id: u64, error: bool) {
        let current = self.loading && self.navigation_id == Some(id);
        self.evidence.record(format!(
            "content {id} error_page={error}{}",
            if current { "" } else { " stale" }
        ));
        if current {
            self.evidence.commit = Some(if error {
                Commit::ErrorPage
            } else {
                Commit::Document
            });
        }
    }

    pub fn note_download(&mut self) {
        let event = format!(
            "download loading={} navigation={:?}",
            self.loading, self.navigation_id
        );
        self.evidence.record(event);
    }

    pub fn navigation_trace(&self) -> Vec<String> {
        self.evidence.trace.iter().cloned().collect()
    }

    pub fn settle(
        &mut self,
        label: &str,
        navigation_id: u64,
        completion: Completion<'_>,
        browsing_history: &BrowsingHistory,
    ) -> Option<Settled> {
        let event = format!(
            "complete {navigation_id} success={} web_error={}",
            completion.success, completion.web_error
        );
        if self.navigation_id != Some(navigation_id) || !self.loading {
            self.evidence.record(format!("{event} stale"));
            return None;
        }
        let own_commit = completion.success || self.evidence.commit == Some(Commit::Document);
        let commit = self.evidence.commit.or(self.evidence.page_changed);
        let mut outcome = classify(completion, commit);
        let shown = completion.source.filter(|source| admit_url(source).is_ok());
        let mut unexplained_failure = None;
        if outcome == Outcome::Abandoned && !abandon_consistent(self, shown) {
            let reason = failure_reason(completion.web_error);
            unexplained_failure = Some(reason);
            outcome = shown.map_or(Outcome::Failed(reason), Outcome::Committed);
        }
        let settled = match outcome {
            Outcome::Committed(url) => self
                .commit(
                    label,
                    navigation_id,
                    Some(url),
                    unexplained_failure.is_none(),
                    browsing_history,
                )
                .then_some(if own_commit {
                    Settled::Committed
                } else {
                    Settled::Adopted
                }),
            Outcome::Failed(reason) => self
                .fail_navigation(label, navigation_id, reason, browsing_history)
                .then_some(Settled::Failed),
            Outcome::Abandoned => {
                self.abandon_navigation(label, navigation_id, completion.source, browsing_history);
                Some(Settled::Abandoned)
            }
        };
        if let Some(reason) = unexplained_failure
            && settled == Some(Settled::Adopted)
            && !self.loading
            && self.last_error.is_none()
        {
            self.last_error = Some(reason);
        }
        self.evidence.record(format!("{event} -> {settled:?}"));
        if !self.loading {
            let shown_failure = if self.last_error.is_none() {
                None
            } else if settled == Some(Settled::Abandoned) {
                self.evidence.shown_failure.take()
            } else {
                shown.map(str::to_owned)
            };
            self.evidence = NavigationEvidence {
                shown_failure,
                trace: std::mem::take(&mut self.evidence.trace),
                ..NavigationEvidence::default()
            };
        } else {
            self.evidence.shown_failure = shown.map(str::to_owned);
        }
        settled
    }

    fn fail_navigation(
        &mut self,
        label: &str,
        navigation_id: u64,
        reason: &'static str,
        browsing_history: &BrowsingHistory,
    ) -> bool {
        if !self.finish(label, navigation_id, None, browsing_history) {
            return false;
        }
        if !self.loading && self.last_error.is_none() {
            self.last_error = Some(reason);
        }
        true
    }

    fn abandon_navigation(
        &mut self,
        label: &str,
        navigation_id: u64,
        source: Option<&str>,
        browsing_history: &BrowsingHistory,
    ) {
        self.history.abandon(navigation_id);
        self.fallback_url = None;
        self.loading = false;
        if let Some(restore) = self.evidence.restore.take() {
            self.title = restore.title;
            self.favicon = restore.favicon;
            self.last_error = restore.error;
        }
        if self.last_error.is_none()
            && let (Some(source), Some(committed)) = (source, self.committed_url.as_deref())
            && source != committed
            && let (Ok(next), Ok(current)) = (admit_url(source), admit_url(committed))
            && next.origin() == current.origin()
        {
            let _ = self.history.same_document(source);
            record_same_document(browsing_history, label, self, source);
            self.committed_url = Some(source.to_owned());
        }
        self.revision = self.revision.wrapping_add(1);
        self.document_revision = self.document_revision.wrapping_add(1);
    }
}

fn abandon_consistent(tab: &TabNavigation, shown: Option<&str>) -> bool {
    let error = tab
        .evidence
        .restore
        .as_ref()
        .map_or(tab.last_error, |restore| restore.error);
    if error.is_some() {
        return shown.is_none() || shown == tab.evidence.shown_failure.as_deref();
    }
    match (shown, tab.committed_url.as_deref()) {
        (None, None) => true,
        (Some(shown), Some(committed)) => {
            shown == committed
                || matches!(
                    (admit_url(shown), admit_url(committed)),
                    (Ok(next), Ok(current)) if next.origin() == current.origin()
                )
        }
        _ => false,
    }
}
