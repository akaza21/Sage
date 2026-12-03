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
fn hibernated_and_waking_tabs_remain_known_for_metadata_and_permissions() {
    let mut tabs = BrowserTabs::<usize>::new();
    tabs.insert("browser-1".into(), 10, false);
    assert!(tabs.start_navigation("browser-1", 1, "https://claude.ai/chat/1"));
    assert!(tabs.finish_navigation("browser-1", 1, Some("https://claude.ai/chat/1")));
    tabs.entries.get_mut("browser-1").unwrap().cover_snapshot =
        Some("data:image/jpeg;base64,/9j/4AAQ".into());

    // Live tab exposes its committed URL and is known.
    assert_eq!(
        tabs.tab_url("browser-1"),
        Some(Some("https://claude.ai/chat/1".into()))
    );
    assert!(tabs.has_known_tab("browser-1"));

    // While hibernating and once hibernated, tab_url and cover_snapshot stay readable.
    let _handle = tabs.prepare_hibernate("browser-1").unwrap();
    assert!(tabs.has_known_tab("browser-1"));
    assert_eq!(
        tabs.tab_url("browser-1"),
        Some(Some("https://claude.ai/chat/1".into()))
    );
    assert_eq!(
        tabs.hibernated
            .get("browser-1")
            .and_then(|saved| saved.cover_snapshot.as_deref()),
        Some("data:image/jpeg;base64,/9j/4AAQ")
    );
    tabs.hibernating.remove("browser-1");
    assert!(tabs.has_known_tab("browser-1"));
    assert_eq!(
        tabs.tab_url("browser-1"),
        Some(Some("https://claude.ai/chat/1".into()))
    );

    // While waking (in `opening`), the tab is still known (callers wait instead of failing).
    let saved = tabs.take_for_wake("browser-1").unwrap().unwrap();
    assert!(tabs.opening.contains("browser-1"));
    assert!(tabs.has_known_tab("browser-1"));

    tabs.restore_from_hibernated("browser-1".into(), 11, saved, true);
    assert!(!tabs.opening.contains("browser-1"));
    assert_eq!(
        tabs.tab_url("browser-1"),
        Some(Some("https://claude.ai/chat/1".into()))
    );
    assert!(!tabs.has_known_tab("browser-999"));
    assert_eq!(tabs.tab_url("browser-999"), None);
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
    let evicted = tabs.select_lru_evictions(4, Some("browser-6"), |_label, tab| ResidencyHold {
        keep_alive: tab.keep_alive,
        ..Default::default()
    });
    assert_eq!(
        evicted,
        vec!["browser-3".to_owned(), "browser-4".to_owned()]
    );
}
