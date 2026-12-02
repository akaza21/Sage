use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use tauri::Webview;

use super::{BrowserTabs, residency::ResidencyTier};

pub(crate) mod commands;
pub(crate) mod store;
pub(crate) mod types;

pub(crate) use store::PinnedAppStore;
pub(crate) use types::{
    FILE_NAME, MAX_PINNED_APPS, PinnedAppAccess, PinnedAppIconKind, PinnedAppPatch,
    PinnedAppRecord, PinnedAppScope, canonical_origin, default_access_for_url, now_millis,
    sanitize_title, validate_icon,
};

#[derive(Debug, Default)]
struct AppTabBindings {
    app_to_tab: BTreeMap<String, String>,
    tab_to_app: BTreeMap<String, String>,
}

impl AppTabBindings {
    fn bind(&mut self, app_id: &str, tab_id: &str) {
        if let Some(old_tab) = self.app_to_tab.insert(app_id.to_owned(), tab_id.to_owned()) {
            self.tab_to_app.remove(&old_tab);
        }
        if let Some(old_app) = self.tab_to_app.insert(tab_id.to_owned(), app_id.to_owned())
            && old_app != app_id
        {
            self.app_to_tab.remove(&old_app);
        }
    }

    fn unbind_tab(&mut self, tab_id: &str) -> Option<String> {
        let app_id = self.tab_to_app.remove(tab_id)?;
        if self
            .app_to_tab
            .get(&app_id)
            .is_some_and(|bound| bound == tab_id)
        {
            self.app_to_tab.remove(&app_id);
        }
        Some(app_id)
    }

    fn unbind_app(&mut self, app_id: &str) -> Option<String> {
        let tab_id = self.app_to_tab.remove(app_id)?;
        if self
            .tab_to_app
            .get(&tab_id)
            .is_some_and(|bound| bound == app_id)
        {
            self.tab_to_app.remove(&tab_id);
        }
        Some(tab_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PinnedAppView {
    pub id: String,
    pub title: String,
    pub url: String,
    pub allowed_origin: String,
    pub icon_kind: PinnedAppIconKind,
    pub icon_value: Option<String>,
    pub scope: PinnedAppScope,
    pub project_id: Option<String>,
    pub agent_access: PinnedAppAccess,
    pub keep_alive: bool,
    pub sort_order: i64,
    pub last_active_at: i64,
    pub created_at: i64,
    pub lifecycle_state: String,
    pub bound_tab_id: Option<String>,
    pub agent_active: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PinnedAppOpenResult {
    pub app: PinnedAppView,
    pub tab_id: String,
    pub created: bool,
}

pub(crate) struct PinnedApps {
    store: PinnedAppStore,
    bindings: Mutex<AppTabBindings>,
    app_locks: Mutex<BTreeMap<String, Arc<Mutex<()>>>>,
    agent_active: Mutex<BTreeSet<String>>,
}

impl PinnedApps {
    pub(crate) fn open(path: &Path) -> Self {
        Self {
            store: PinnedAppStore::open(path),
            bindings: Mutex::new(AppTabBindings::default()),
            app_locks: Mutex::new(BTreeMap::new()),
            agent_active: Mutex::new(BTreeSet::new()),
        }
    }

    pub(crate) fn store(&self) -> &PinnedAppStore {
        &self.store
    }

    pub(crate) fn bind_tab(&self, app_id: &str, tab_id: &str) {
        if let Ok(mut bindings) = self.bindings.lock() {
            bindings.bind(app_id, tab_id);
        }
    }

    pub(crate) fn unbind_tab(&self, tab_id: &str) -> Option<String> {
        self.bindings.lock().ok()?.unbind_tab(tab_id)
    }

    pub(crate) fn unbind_app(&self, app_id: &str) -> Option<String> {
        if let Ok(mut locks) = self.app_locks.lock() {
            locks.remove(app_id);
        }
        self.bindings.lock().ok()?.unbind_app(app_id)
    }

    pub(crate) fn bound_tab(&self, app_id: &str) -> Option<String> {
        self.bindings.lock().ok()?.app_to_tab.get(app_id).cloned()
    }

    pub(crate) fn bound_app_for_tab(&self, tab_id: &str) -> Option<String> {
        self.bindings.lock().ok()?.tab_to_app.get(tab_id).cloned()
    }

    pub(crate) fn app_mutex(&self, app_id: &str) -> Arc<Mutex<()>> {
        let mut locks = self
            .app_locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if locks.len() >= MAX_PINNED_APPS && !locks.contains_key(app_id) {
            locks.clear();
        }
        Arc::clone(
            locks
                .entry(app_id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }

    pub(crate) fn set_agent_active(&self, app_id: &str, active: bool) {
        if let Ok(mut set) = self.agent_active.lock() {
            if active {
                set.insert(app_id.to_owned());
            } else {
                set.remove(app_id);
            }
        }
    }

    pub(crate) fn is_agent_active(&self, app_id: &str) -> bool {
        self.agent_active
            .lock()
            .ok()
            .is_some_and(|set| set.contains(app_id))
    }

    pub(in crate::browser) fn lifecycle_for_record(
        &self,
        tabs: &BrowserTabs<Webview>,
        app_id: &str,
    ) -> (&'static str, Option<String>) {
        let Some(tab_id) = self.bound_tab(app_id) else {
            return ("cold", None);
        };
        if let Some(tab) = tabs.entries.get(&tab_id) {
            let state = match tab.residency {
                ResidencyTier::Active => "active",
                ResidencyTier::Hidden { .. } | ResidencyTier::Frozen { .. } => "sleeping",
            };
            (state, Some(tab_id))
        } else if tabs.hibernated.contains_key(&tab_id) {
            ("cold", Some(tab_id))
        } else {
            ("cold", None)
        }
    }

    pub(in crate::browser) fn view_for(
        &self,
        tabs: &BrowserTabs<Webview>,
        record: PinnedAppRecord,
    ) -> PinnedAppView {
        let (lifecycle_state, bound_tab_id) = self.lifecycle_for_record(tabs, &record.id);
        let agent_active = self.is_agent_active(&record.id);
        PinnedAppView {
            id: record.id,
            title: record.title,
            url: record.url,
            allowed_origin: record.allowed_origin,
            icon_kind: record.icon_kind,
            icon_value: record.icon_value,
            scope: record.scope,
            project_id: record.project_id,
            agent_access: record.agent_access,
            keep_alive: record.keep_alive,
            sort_order: record.sort_order,
            last_active_at: record.last_active_at,
            created_at: record.created_at,
            lifecycle_state: lifecycle_state.to_owned(),
            bound_tab_id,
            agent_active,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_tab_bindings_rebind_and_unbind_stay_symmetric() {
        let mut bindings = AppTabBindings::default();
        bindings.bind("app_a", "browser-1");
        assert_eq!(
            bindings.app_to_tab.get("app_a").map(String::as_str),
            Some("browser-1")
        );
        assert_eq!(
            bindings.tab_to_app.get("browser-1").map(String::as_str),
            Some("app_a")
        );

        // Rebinding app_a to browser-2 clears the stale browser-1 reverse mapping.
        bindings.bind("app_a", "browser-2");
        assert!(!bindings.tab_to_app.contains_key("browser-1"));
        assert_eq!(
            bindings.tab_to_app.get("browser-2").map(String::as_str),
            Some("app_a")
        );

        // Rebinding browser-2 to app_b clears app_a's forward mapping.
        bindings.bind("app_b", "browser-2");
        assert!(!bindings.app_to_tab.contains_key("app_a"));
        assert_eq!(bindings.unbind_tab("browser-2").as_deref(), Some("app_b"));
        assert!(bindings.app_to_tab.is_empty());
        assert!(bindings.tab_to_app.is_empty());
    }
}
