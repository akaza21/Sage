//! Three-tier in-app browser residency state machine:
//! - Tier 1 (`Hidden`): `LOW` memory target while hidden in the background.
//! - Tier 2 (`Frozen`): CDP `Page.setWebLifecycleState("frozen")` after `FREEZE_AFTER`.
//! - Tier 3 (`Hibernated`): destroys the child WebView after `HIBERNATE_AFTER` while
//!   retaining URL, title, zoom, navigation history, and preview snapshot for restore.

use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager, Webview};

use super::{
    BrowserState, BrowserTab, BrowserTabs, admit_url, downloads,
    history::BrowserHistory,
    lifecycle,
    platform::{self, BrowserPlatformBridge},
};

pub(crate) const FREEZE_AFTER: Duration = Duration::from_secs(45);
pub(crate) const HIBERNATE_AFTER: Duration = Duration::from_secs(180);
const SWEEP_INTERVAL: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResidencyTier {
    Active,
    Hidden { since: Instant },
    Frozen { since: Instant },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ResidencyHold {
    pub(crate) agent_held: bool,
    pub(crate) active_downloads: usize,
    pub(crate) annotating: bool,
    pub(crate) pending_permissions: usize,
    pub(crate) loading: bool,
    pub(crate) covered: bool,
    pub(crate) keep_alive: bool,
}

impl ResidencyHold {
    pub(crate) fn blocks_sleep(self) -> bool {
        self.agent_held
            || self.active_downloads > 0
            || self.annotating
            || self.pending_permissions > 0
            || self.loading
            || self.covered
            || self.keep_alive
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResidencyStep {
    Freeze,
    Unfreeze,
    Hibernate,
}

pub(crate) fn evaluate_transition(
    tier: &ResidencyTier,
    hold: ResidencyHold,
    now: Instant,
    freeze_after: Duration,
    hibernate_after: Duration,
) -> Option<ResidencyStep> {
    match tier {
        ResidencyTier::Active => None,
        ResidencyTier::Hidden { since } => {
            if !hold.blocks_sleep() && now.saturating_duration_since(*since) >= freeze_after {
                Some(ResidencyStep::Freeze)
            } else {
                None
            }
        }
        ResidencyTier::Frozen { since } => {
            if hold.blocks_sleep() {
                Some(ResidencyStep::Unfreeze)
            } else if now.saturating_duration_since(*since) >= hibernate_after {
                Some(ResidencyStep::Hibernate)
            } else {
                None
            }
        }
    }
}

pub(super) struct HibernatedTab {
    pub(super) url: Option<String>,
    pub(super) title: Option<String>,
    pub(super) favicon: Option<String>,
    pub(super) zoom_percent: u16,
    pub(super) revision: u64,
    pub(super) document_revision: u64,
    pub(super) history: BrowserHistory,
    pub(super) cover_snapshot: Option<String>,
    pub(super) agent: bool,
    pub(super) keep_alive: bool,
}

impl<T> BrowserTabs<T> {
    pub(super) fn mark_hidden(&mut self, label: &str, covered: bool, now: Instant) {
        if let Some(tab) = self.entries.get_mut(label) {
            tab.covered = covered;
            if !covered {
                tab.residency = match tab.residency {
                    ResidencyTier::Frozen { since } => ResidencyTier::Frozen { since },
                    _ => ResidencyTier::Hidden { since: now },
                };
            }
        }
    }

    pub(super) fn mark_active(&mut self, label: &str) -> bool {
        let Some(tab) = self.entries.get_mut(label) else {
            return false;
        };
        tab.covered = false;
        tab.last_active_at = Instant::now();
        let was_frozen = matches!(tab.residency, ResidencyTier::Frozen { .. });
        tab.residency = ResidencyTier::Active;
        was_frozen
    }

    #[cfg(test)]
    pub(super) fn has_tab(&self, label: &str) -> bool {
        self.entries.contains_key(label) || self.hibernated.contains_key(label)
    }

    pub(super) fn take_for_wake(&mut self, label: &str) -> Result<Option<HibernatedTab>, String> {
        if self.hibernating.contains(label) || self.opening.contains(label) {
            return Err("browser tab is settling; retry".into());
        }
        let Some(saved) = self.hibernated.remove(label) else {
            return Ok(None);
        };
        self.opening.insert(label.to_owned());
        Ok(Some(saved))
    }

    pub(super) fn restore_from_hibernated(
        &mut self,
        label: String,
        handle: T,
        saved: HibernatedTab,
        loading: bool,
    ) {
        self.opening.remove(&label);
        self.entries.insert(
            label,
            BrowserTab {
                handle,
                #[cfg(windows)]
                developer: super::devtools::developer_session::Slot::default(),
                visibility: std::sync::Arc::default(),
                loading,
                title: saved.title,
                favicon: saved.favicon,
                zoom_percent: saved.zoom_percent,
                device: super::device::TabDevice::default(),
                navigation_id: None,
                revision: saved.revision.wrapping_add(1),
                document_revision: saved.document_revision,
                committed_url: saved.url,
                visited_url: None,
                history: saved.history,
                fallback_url: None,
                last_error: None,
                evidence: super::navigation::NavigationEvidence::default(),
                residency: ResidencyTier::Active,
                last_active_at: Instant::now(),
                keep_alive: saved.keep_alive,
                covered: false,
                cover_snapshot: saved.cover_snapshot,
                agent: saved.agent,
            },
        );
    }

    pub(super) fn prepare_hibernate(&mut self, label: &str) -> Option<T> {
        if self.closing.contains(label)
            || self.opening.contains(label)
            || self.hibernating.contains(label)
        {
            return None;
        }
        let tab = self.entries.remove(label)?;
        self.hibernating.insert(label.to_owned());
        self.hibernated.insert(
            label.to_owned(),
            HibernatedTab {
                url: tab.committed_url,
                title: tab.title,
                favicon: tab.favicon,
                zoom_percent: tab.zoom_percent,
                revision: tab.revision,
                document_revision: tab.document_revision,
                history: tab.history,
                cover_snapshot: tab.cover_snapshot,
                agent: tab.agent,
                keep_alive: tab.keep_alive,
            },
        );
        Some(tab.handle)
    }

    pub(super) fn rollback_hibernate(&mut self, label: &str, handle: T) {
        self.hibernating.remove(label);
        if let Some(saved) = self.hibernated.remove(label) {
            self.restore_from_hibernated(label.to_owned(), handle, saved, false);
        }
    }
}

pub(crate) fn ensure_monitor_started(app: &AppHandle, state: &BrowserState) {
    if state
        .residency_monitor
        .swap(true, std::sync::atomic::Ordering::AcqRel)
    {
        return;
    }
    let monitor_app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(SWEEP_INTERVAL);
        interval.tick().await;
        loop {
            interval.tick().await;
            if monitor_app.get_window("main").is_none() {
                break;
            }
            let browser = monitor_app.state::<BrowserState>();
            sweep_once(&monitor_app, &browser).await;
        }
    });
}

pub(crate) async fn ensure_live_tab(
    app: &AppHandle,
    state: &BrowserState,
    tab_id: &str,
) -> Result<Webview, String> {
    let mut wake_waits = 0u8;
    let saved = loop {
        enum Lookup {
            Live(Webview, bool),
            Wake(HibernatedTab),
            WaitOpening,
            Missing,
        }
        let lookup = {
            let mut tabs = state.tabs.lock().map_err(|error| error.to_string())?;
            if let Some(webview) = tabs.handle(tab_id).cloned() {
                let was_frozen = tabs.mark_active(tab_id);
                Lookup::Live(webview, was_frozen)
            } else if tabs.opening.contains(tab_id) {
                Lookup::WaitOpening
            } else if let Some(saved) = tabs.take_for_wake(tab_id)? {
                Lookup::Wake(saved)
            } else {
                Lookup::Missing
            }
        };
        match lookup {
            Lookup::Live(webview, was_frozen) => {
                if was_frozen {
                    super::memory_target::resume(&webview);
                    let resume_view = webview.clone();
                    let _ = tauri::async_runtime::spawn_blocking(move || {
                        let _ = platform::bridge().set_web_lifecycle_state(&resume_view, false);
                    })
                    .await;
                }
                return Ok(webview);
            }
            Lookup::Wake(saved) => break saved,
            Lookup::WaitOpening if wake_waits < 80 => {
                wake_waits += 1;
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            Lookup::WaitOpening | Lookup::Missing => {
                return Err("browser tab unavailable".into());
            }
        }
    };
    let window = app.get_window("main").ok_or("main window unavailable")?;
    let target = saved.url.as_deref().and_then(|url| admit_url(url).ok());
    let created =
        lifecycle::builder::create_tab_webview(app, &window, &state.profile_dir, tab_id, None);
    let webview = match created {
        Ok(webview) => webview,
        Err(error) => {
            if let Ok(mut tabs) = state.tabs.lock() {
                tabs.opening.remove(tab_id);
                tabs.hibernated.insert(tab_id.to_owned(), saved);
            }
            return Err(error);
        }
    };
    let zoom = f64::from(saved.zoom_percent) / 100.0;
    let agent = saved.agent;
    {
        let mut tabs = state.tabs.lock().map_err(|error| error.to_string())?;
        tabs.restore_from_hibernated(tab_id.to_owned(), webview.clone(), saved, target.is_some());
    }
    if let Ok(mut downloads) = state.downloads.lock() {
        downloads.set_provenance(
            tab_id,
            if agent {
                downloads::NavigationProvenance::Agent
            } else {
                downloads::NavigationProvenance::User
            },
        );
    }
    if zoom != 1.0 {
        let _ = webview.set_zoom(zoom);
    }
    lifecycle::register_tab_hooks(app, &webview).await?;
    if let Some(url) = target {
        webview
            .navigate(url)
            .map_err(|error| format!("browser wake navigation failed: {error}"))?;
    }
    let _ = app.emit_to(
        "main",
        "browser:residency",
        serde_json::json!({ "tabId": tab_id, "tier": "active" }),
    );
    super::virtual_pool::evict_lru_excess(app, state, Some(tab_id)).await;
    Ok(webview)
}

pub(crate) async fn sweep_once(app: &AppHandle, state: &BrowserState) {
    let now = Instant::now();
    let mut to_freeze: Vec<(String, Webview)> = Vec::new();
    let mut to_unfreeze: Vec<(String, Webview)> = Vec::new();
    let mut to_hibernate: Vec<(String, Webview)> = Vec::new();
    {
        let acp = &app.state::<crate::state::AppState>().acp;
        let Ok(mut tabs) = state.tabs.lock() else {
            return;
        };
        let downloads = state.downloads.lock().ok();
        let permissions = state.permissions.lock().ok();
        let labels: Vec<String> = tabs.entries.keys().cloned().collect();
        for label in labels {
            let Some(tab) = tabs.entries.get(&label) else {
                continue;
            };
            let hold = ResidencyHold {
                agent_held: acp.browser_agent_control(&label).is_some(),
                active_downloads: downloads
                    .as_ref()
                    .map_or(0, |registry| registry.views(&label).len()),
                annotating: state.annotate.is_annotating(&label)
                    || state.annotate.is_frozen(&label),
                pending_permissions: permissions
                    .as_ref()
                    .map_or(0, |perms| perms.pending(&label).len()),
                loading: tab.loading,
                covered: tab.covered,
                keep_alive: tab.keep_alive,
            };
            let step =
                evaluate_transition(&tab.residency, hold, now, FREEZE_AFTER, HIBERNATE_AFTER);
            let webview = tab.handle.clone();
            match step {
                Some(ResidencyStep::Freeze) => {
                    if let Some(tab_mut) = tabs.entries.get_mut(&label)
                        && let ResidencyTier::Hidden { since } = tab_mut.residency
                    {
                        tab_mut.residency = ResidencyTier::Frozen { since };
                        to_freeze.push((label, webview));
                    }
                }
                Some(ResidencyStep::Unfreeze) => {
                    if let Some(tab_mut) = tabs.entries.get_mut(&label)
                        && let ResidencyTier::Frozen { since } = tab_mut.residency
                    {
                        tab_mut.residency = ResidencyTier::Hidden { since };
                        to_unfreeze.push((label, webview));
                    }
                }
                Some(ResidencyStep::Hibernate) => {
                    if let Some(handle) = tabs.prepare_hibernate(&label) {
                        to_hibernate.push((label, handle));
                    }
                }
                None => {}
            }
        }
    }

    for (_label, webview) in to_freeze {
        super::memory_target::try_suspend(&webview);
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _ = platform::bridge().set_web_lifecycle_state(&webview, true);
        })
        .await;
    }
    for (_label, webview) in to_unfreeze {
        super::memory_target::resume(&webview);
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _ = platform::bridge().set_web_lifecycle_state(&webview, false);
        })
        .await;
    }
    super::virtual_pool::hibernate_webviews(app, state, to_hibernate).await;
    super::virtual_pool::evict_lru_excess(app, state, None).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transitions_through_hidden_frozen_and_hibernated_when_unheld() {
        let t0 = Instant::now();
        let hold = ResidencyHold::default();
        assert_eq!(
            evaluate_transition(
                &ResidencyTier::Active,
                hold,
                t0 + FREEZE_AFTER,
                FREEZE_AFTER,
                HIBERNATE_AFTER
            ),
            None
        );
        let hidden = ResidencyTier::Hidden { since: t0 };
        assert_eq!(
            evaluate_transition(
                &hidden,
                hold,
                t0 + FREEZE_AFTER / 2,
                FREEZE_AFTER,
                HIBERNATE_AFTER
            ),
            None
        );
        assert_eq!(
            evaluate_transition(
                &hidden,
                hold,
                t0 + FREEZE_AFTER,
                FREEZE_AFTER,
                HIBERNATE_AFTER
            ),
            Some(ResidencyStep::Freeze)
        );
        let frozen = ResidencyTier::Frozen { since: t0 };
        assert_eq!(
            evaluate_transition(
                &frozen,
                hold,
                t0 + HIBERNATE_AFTER,
                FREEZE_AFTER,
                HIBERNATE_AFTER
            ),
            Some(ResidencyStep::Hibernate)
        );
    }

    #[test]
    fn cdp_agent_downloads_cover_or_loading_holds_block_freeze_and_hibernate() {
        let t0 = Instant::now();
        let long = t0 + HIBERNATE_AFTER + Duration::from_secs(60);
        let hidden = ResidencyTier::Hidden { since: t0 };
        let frozen = ResidencyTier::Frozen { since: t0 };
        for hold in [
            ResidencyHold {
                agent_held: true,
                ..Default::default()
            },
            ResidencyHold {
                active_downloads: 1,
                ..Default::default()
            },
            ResidencyHold {
                annotating: true,
                ..Default::default()
            },
            ResidencyHold {
                pending_permissions: 1,
                ..Default::default()
            },
            ResidencyHold {
                loading: true,
                ..Default::default()
            },
            ResidencyHold {
                covered: true,
                ..Default::default()
            },
        ] {
            assert_eq!(
                evaluate_transition(&hidden, hold, long, FREEZE_AFTER, HIBERNATE_AFTER),
                None
            );
            assert_eq!(
                evaluate_transition(&frozen, hold, long, FREEZE_AFTER, HIBERNATE_AFTER),
                Some(ResidencyStep::Unfreeze)
            );
        }
    }

    #[test]
    fn hibernated_tab_preserves_metadata_across_hibernate_and_restore() {
        let mut tabs = BrowserTabs::<usize>::new();
        tabs.insert("browser-1".into(), 10, false);
        assert!(tabs.start_navigation("browser-1", 1, "https://example.com/docs"));
        assert!(tabs.finish_navigation("browser-1", 1, Some("https://example.com/docs")));
        assert!(tabs.set_document_title("browser-1", "https://example.com/docs", "Docs"));
        assert!(tabs.set_zoom_percent("browser-1", 125));
        let now = Instant::now();
        tabs.mark_hidden("browser-1", false, now);

        let handle = tabs.prepare_hibernate("browser-1").unwrap();
        assert_eq!(handle, 10);
        assert!(tabs.handle("browser-1").is_none());
        assert!(tabs.has_tab("browser-1"));
        assert_eq!(tabs.slot_count(), 1);
        tabs.hibernating.remove("browser-1");

        let saved = tabs.take_for_wake("browser-1").unwrap().unwrap();
        assert_eq!(saved.url.as_deref(), Some("https://example.com/docs"));
        assert_eq!(saved.title.as_deref(), Some("Docs"));
        assert_eq!(saved.zoom_percent, 125);

        tabs.restore_from_hibernated("browser-1".into(), 22, saved, true);
        assert_eq!(tabs.handle("browser-1"), Some(&22));
        let snap = tabs.snapshot("browser-1").unwrap();
        assert_eq!(snap.zoom_percent, 125);
        assert_eq!(snap.title.as_deref(), Some("Docs"));
    }

    #[test]
    fn lru_eviction_caps_live_webviews_and_respects_active_and_keep_alive_tabs() {
        let mut tabs = BrowserTabs::<usize>::new();
        let t0 = Instant::now();
        for index in 1..=6 {
            let label = format!("browser-{index}");
            tabs.insert(label.clone(), index, false);
            if let Some(tab) = tabs.entries.get_mut(&label) {
                tab.last_active_at = t0 + Duration::from_secs(index as u64);
                tab.residency = ResidencyTier::Hidden { since: t0 };
            }
        }
        // Keep browser-1 active (never evict) and browser-2 keep_alive (never evict).
        tabs.entries.get_mut("browser-1").unwrap().residency = ResidencyTier::Active;
        tabs.set_keep_alive("browser-2", true);
        let evicted =
            tabs.select_lru_evictions(4, Some("browser-6"), |_label, tab| ResidencyHold {
                keep_alive: tab.keep_alive,
                ..Default::default()
            });
        assert_eq!(
            evicted,
            vec!["browser-3".to_owned(), "browser-4".to_owned()]
        );
    }
}
