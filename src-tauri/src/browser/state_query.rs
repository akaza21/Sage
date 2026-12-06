use super::{BrowserState, BrowserTabs};
use std::collections::HashSet;
use tauri::State;

#[cfg(all(test, windows, feature = "acp-fixture", debug_assertions))]
mod late_metadata_tests;

#[tauri::command]
pub(crate) async fn browser_live_tabs(
    state: State<'_, BrowserState>,
) -> Result<Vec<String>, String> {
    let tabs = state.tabs.lock().map_err(|error| error.to_string())?;
    Ok(tabs
        .entries
        .keys()
        .chain(tabs.hibernated.keys())
        .cloned()
        .collect())
}

pub(crate) async fn wait_until_not_opening(
    state: &BrowserState,
    tab_id: &str,
) -> Result<(), String> {
    for _ in 0..super::residency::WAKE_WAIT_ATTEMPTS {
        let opening = state
            .tabs
            .lock()
            .map_err(|error| error.to_string())?
            .opening
            .contains(tab_id);
        if !opening {
            return Ok(());
        }
        tokio::time::sleep(super::residency::WAKE_WAIT_INTERVAL).await;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn browser_history(
    state: State<'_, BrowserState>,
    tab_id: String,
) -> Result<Vec<String>, String> {
    wait_until_not_opening(&state, &tab_id).await?;
    let tabs = state.tabs.lock().map_err(|error| error.to_string())?;
    let history = if let Some(tab) = tabs.entries.get(&tab_id) {
        &tab.nav.history
    } else if let Some(saved) = tabs.hibernated.get(&tab_id) {
        &saved.history
    } else {
        return Err("browser tab unavailable".into());
    };
    Ok(history.recent().map(str::to_owned).collect())
}

#[tauri::command]
pub(crate) async fn browser_suggested_sites(
    state: State<'_, BrowserState>,
) -> Result<Vec<String>, String> {
    let tabs = state.tabs.lock().map_err(|error| error.to_string())?;
    let mut seen = HashSet::new();
    let mut sites = Vec::new();
    for tab in tabs.entries.values() {
        for url in tab.nav.history.recent() {
            let Ok(parsed) = url::Url::parse(url) else {
                continue;
            };
            let origin = parsed.origin().ascii_serialization();
            if seen.insert(origin) {
                sites.push(url.to_owned());
                if sites.len() == 4 {
                    return Ok(sites);
                }
            }
        }
    }
    Ok(sites)
}

impl BrowserState {
    pub(crate) fn settled_tab(&self, label: &str) -> Result<(String, u64), String> {
        let tabs = self.tabs.lock().map_err(|error| error.to_string())?;
        tabs.settled_tab(label)
    }

    pub(crate) fn tab_exists(&self, label: &str) -> bool {
        self.tabs.lock().ok().is_some_and(|tabs| {
            tabs.entries.contains_key(label) || tabs.hibernated.contains_key(label)
        })
    }

    pub(crate) fn tab_is_live(&self, label: &str) -> bool {
        self.tabs
            .lock()
            .ok()
            .is_some_and(|tabs| tabs.entries.contains_key(label))
    }

    pub(crate) fn set_tab_keep_alive(&self, label: &str, keep_alive: bool) {
        if let Ok(mut tabs) = self.tabs.lock() {
            tabs.set_keep_alive(label, keep_alive);
        }
    }

    pub(crate) fn pinned_app_lifecycle(&self, app_id: &str) -> (&'static str, Option<String>) {
        self.tabs
            .lock()
            .ok()
            .map(|tabs| self.pinned_apps.lifecycle_for_record(&tabs, app_id))
            .unwrap_or(("cold", None))
    }
}

impl<T> BrowserTabs<T> {
    pub(super) fn tab_url(&self, label: &str) -> Option<Option<String>> {
        if let Some(tab) = self.entries.get(label) {
            Some(tab.nav.committed_url.clone())
        } else {
            self.hibernated.get(label).map(|saved| saved.url.clone())
        }
    }

    pub(super) fn has_known_tab(&self, label: &str) -> bool {
        self.entries.contains_key(label)
            || self.hibernated.contains_key(label)
            || self.opening.contains(label)
            || self.hibernating.contains(label)
    }

    fn settled_tab(&self, label: &str) -> Result<(String, u64), String> {
        let url = self.openable_url(label)?;
        let revision = self
            .entries
            .get(label)
            .ok_or("browser tab unavailable")?
            .nav
            .document_revision;
        Ok((url, revision))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_attachment_revision_survives_late_title_and_favicon_updates() {
        let mut tabs = BrowserTabs::<usize>::new();
        tabs.insert("browser-1".into(), 1, false);
        assert!(tabs.start_navigation("browser-1", 1, "https://example.com/"));
        assert!(tabs.finish_navigation("browser-1", 1, Some("https://example.com/")));
        let attached = tabs.settled_tab("browser-1").unwrap();
        let projected = tabs.snapshot("browser-1").unwrap().revision;
        assert!(tabs.set_document_title("browser-1", &attached.0, "Late title"));
        assert_eq!(tabs.settled_tab("browser-1").unwrap(), attached);
        let mut png = vec![0_u8; 45];
        png[..16].copy_from_slice(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        png[16..20].copy_from_slice(&1_u32.to_be_bytes());
        png[20..24].copy_from_slice(&1_u32.to_be_bytes());
        png[33..].copy_from_slice(b"\0\0\0\0IEND\xaeB`\x82");
        assert!(tabs.set_favicon_png("browser-1", &attached.0, 1, Some(&png)));
        assert_eq!(tabs.settled_tab("browser-1").unwrap(), attached);
        assert!(tabs.snapshot("browser-1").unwrap().revision > projected);
        assert!(tabs.set_zoom_percent("browser-1", 125));
        assert_eq!(tabs.settled_tab("browser-1").unwrap(), attached);
        assert!(tabs.source_changed("browser-1", "https://example.com/#next"));
        assert_ne!(tabs.settled_tab("browser-1").unwrap().1, attached.1);
        assert!(tabs.start_navigation("browser-1", 2, &attached.0));
        assert!(tabs.settled_tab("browser-1").is_err());
        assert!(tabs.finish_navigation("browser-1", 2, Some(&attached.0)));
        assert_ne!(tabs.settled_tab("browser-1").unwrap().1, attached.1);
    }
}
