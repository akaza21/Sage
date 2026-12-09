use crate::browser::BrowserTabs;
use sage_browser::{NavigationCompletion, NavigationSettled};

impl<T> BrowserTabs<T> {
    pub(in crate::browser) fn start_navigation(
        &mut self,
        label: &str,
        navigation_id: u64,
        url: &str,
    ) -> bool {
        self.entries
            .get_mut(label)
            .is_some_and(|tab| tab.nav.start(navigation_id, url))
    }

    #[cfg(test)]
    pub(in crate::browser) fn finish_navigation(
        &mut self,
        label: &str,
        navigation_id: u64,
        url: Option<&str>,
    ) -> bool {
        let Some(tab) = self.entries.get_mut(label) else {
            return false;
        };
        if tab
            .nav
            .finish(label, navigation_id, url, &self.browsing_history)
        {
            tab.cover_snapshot = None;
            tab.cover_snapshot_at = None;
            true
        } else {
            false
        }
    }

    pub(in crate::browser) fn source_changed(&mut self, label: &str, url: &str) -> bool {
        let Some(tab) = self.entries.get_mut(label) else {
            return false;
        };
        if tab.nav.source_changed(label, url, &self.browsing_history) {
            tab.cover_snapshot = None;
            tab.cover_snapshot_at = None;
            true
        } else {
            false
        }
    }

    pub(in crate::browser) fn set_document_title(
        &mut self,
        label: &str,
        url: &str,
        raw: &str,
    ) -> bool {
        self.entries.get_mut(label).is_some_and(|tab| {
            tab.nav
                .set_document_title(label, url, raw, &self.browsing_history)
        })
    }

    pub(in crate::browser) fn set_favicon_png(
        &mut self,
        label: &str,
        url: &str,
        navigation_id: u64,
        bytes: Option<&[u8]>,
    ) -> bool {
        self.entries
            .get_mut(label)
            .is_some_and(|tab| tab.nav.set_favicon_png(url, navigation_id, bytes))
    }

    pub(in crate::browser) fn note_content_loading(&mut self, label: &str, id: u64, error: bool) {
        if let Some(tab) = self.entries.get_mut(label) {
            tab.nav.note_content_loading(id, error);
        }
    }

    pub(in crate::browser) fn note_download(&mut self, label: &str) {
        if let Some(tab) = self.entries.get_mut(label) {
            tab.nav.note_download();
        }
    }

    #[cfg(any(test, feature = "native-lane"))]
    pub(in crate::browser) fn navigation_trace(&self, label: &str) -> Vec<String> {
        self.entries
            .get(label)
            .map(|tab| tab.nav.navigation_trace())
            .unwrap_or_default()
    }

    pub(in crate::browser) fn settle_navigation(
        &mut self,
        label: &str,
        navigation_id: u64,
        completion: NavigationCompletion<'_>,
    ) -> Option<NavigationSettled> {
        let tab = self.entries.get_mut(label)?;
        let settled = tab
            .nav
            .settle(label, navigation_id, completion, &self.browsing_history);
        if matches!(
            settled,
            Some(
                NavigationSettled::Committed
                    | NavigationSettled::Adopted
                    | NavigationSettled::Failed
            )
        ) {
            tab.cover_snapshot = None;
            tab.cover_snapshot_at = None;
        }
        settled
    }

    pub(in crate::browser) fn traverse(
        &mut self,
        label: &str,
        direction: i8,
    ) -> Result<String, String> {
        self.entries
            .get_mut(label)
            .ok_or("browser tab unavailable")?
            .nav
            .traverse(direction)
            .map_err(|error| error.to_string())
    }

    pub(in crate::browser) fn cancel_traversal(&mut self, label: &str) {
        if let Some(tab) = self.entries.get_mut(label) {
            tab.nav.cancel_traversal();
        }
    }

    pub(in crate::browser) fn native_history_aligned(&self, label: &str) -> bool {
        self.entries
            .get(label)
            .is_some_and(|tab| tab.nav.native_history_aligned())
    }

    pub(in crate::browser) fn mark_native_history_diverged(&mut self, label: &str) {
        if let Some(tab) = self.entries.get_mut(label) {
            tab.nav.mark_native_history_diverged();
        }
    }

    pub(in crate::browser) fn take_fallback(&mut self, label: &str) -> Option<String> {
        self.entries.get_mut(label)?.nav.take_fallback()
    }

    pub(in crate::browser) fn abort_fallback(&mut self, label: &str) {
        if let Some(tab) = self.entries.get_mut(label) {
            tab.nav.abort_fallback();
        }
    }
}
