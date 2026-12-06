use std::sync::Arc;

use super::BrowserState;
pub(super) use sage_browser::visibility::PageVisibility;

impl BrowserState {
    pub(crate) fn tab_is_sleeping(&self, label: &str) -> bool {
        self.page_visibility_for_tab(label)
            .is_none_or(|visibility| visibility.asleep())
    }
    pub(super) fn page_visibility_for_tab(&self, label: &str) -> Option<Arc<PageVisibility>> {
        Some(
            self.tabs
                .lock()
                .ok()?
                .entries
                .get(label)?
                .visibility
                .clone(),
        )
    }
}

#[cfg(test)]
#[path = "visibility_tests.rs"]
mod tests;
