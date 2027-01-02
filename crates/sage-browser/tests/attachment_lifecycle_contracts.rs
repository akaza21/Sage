//! Black-box hidden-tab frame/tick suppression and unload resource cleanup contracts (#1439).
//!
//! Contracts locked in:
//! 1. `TabFrameGate` stops frames/ticks while frozen, resumes on wake, and stays permanently closed after unload.
//! 2. `BrowserAttachments::suspend_tab` / `release_tab_resources` / `unload_tab` run all worker and diagnostic
//!    release callbacks, honor active `DiagnosticOperation` deferral, drop `AttachmentLanes` + `SubscriptionTable`
//!    entries, and reject suspended `ingest_cdp_event` payloads.
//! 3. Active automation (`has_active_automation_for_tab`) and active downloads (`has_active_downloads_for_tab`)
//!    protect eligible hidden tabs until user takeover, detach/unload, or download settlement.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_browser::{
    AttachmentLanes, BrowserAttachments, BrowserFailure, BrowserScope, DiagnosticRings,
    DownloadRegistry, NavigationProvenance, Subscription, SubscriptionTable, TabFrameGate,
    ingest_cdp_event,
};

struct CountingSub(Arc<AtomicUsize>);
impl Subscription for CountingSub {
    fn unregister(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }
}

#[test]
fn frame_gate_suppresses_hidden_frames_and_ticks_and_stays_closed_after_unload() {
    let gate = TabFrameGate::new();
    assert!(gate.admit_frame());
    assert!(gate.admit_tick());
    assert_eq!(gate.freeze_epoch(), 0);

    gate.set_frozen(true);
    assert!(gate.is_frozen());
    assert_eq!(gate.freeze_epoch(), 1);
    for _ in 0..10 {
        assert!(!gate.admit_frame());
        assert!(!gate.admit_tick());
    }

    // Waking restores frame & tick admission.
    gate.set_frozen(false);
    assert!(!gate.is_frozen());
    assert!(gate.admit_frame());
    assert!(gate.admit_tick());

    // Unload closes permanently; subsequent thaw attempts are ignored.
    gate.unload();
    assert!(gate.is_unloaded() && gate.is_frozen());
    gate.set_frozen(false);
    assert!(gate.is_frozen());
    assert!(!gate.admit_frame());
    assert!(!gate.admit_tick());

    let stats = gate.stats();
    assert_eq!(stats.frames_emitted, 2);
    assert_eq!(stats.frames_suppressed, 11);
    assert_eq!(stats.ticks_suppressed, 11);
    assert_eq!(stats.freeze_epoch, 2);
}

#[test]
fn suspend_and_unload_reclaim_worker_diagnostic_and_lane_resources_across_cycles() {
    let attachments = BrowserAttachments::default();
    let project = SageProjectId::parse("proj-browser-lifecycle").unwrap();
    let chat = SageChatId::new();
    let mut lanes: AttachmentLanes<Arc<AtomicUsize>> = AttachmentLanes::default();
    let mut subs: SubscriptionTable<CountingSub> = SubscriptionTable::default();
    let worker_releases = Arc::new(AtomicUsize::new(0));
    let diag_releases = Arc::new(AtomicUsize::new(0));
    let unregisters = Arc::new(AtomicUsize::new(0));
    let cancelled = AtomicBool::new(false);

    for cycle in 1..=6u64 {
        let label = format!("browser-{cycle}");
        let url = format!("https://example.test/tab/{cycle}");
        attachments
            .attach(project.clone(), chat.clone(), &label, &url, cycle)
            .unwrap();
        let lease = attachments.resolve(&project, &chat).unwrap();
        let gate = TabFrameGate::new();

        let wr = Arc::clone(&worker_releases);
        let gate_drop = gate.clone();
        lease
            .bind_resources(
                lease.resource_generation(),
                || true,
                Box::new(move || {
                    gate_drop.unload();
                    wr.fetch_add(1, Ordering::AcqRel);
                }),
            )
            .unwrap();
        assert!(lease.has_bound_resources());

        let scope = lease.diagnostic_scope().expect("live scope");
        let dr = Arc::clone(&diag_releases);
        let sub_lease = scope
            .with_registered_diagnostics(|| {
                let sub = subs.attach_scoped_once(
                    &label,
                    Some(scope.clone()),
                    &cancelled,
                    DiagnosticRings::default(),
                    |_, _| Ok(CountingSub(Arc::clone(&unregisters))),
                )?;
                sub.activate()?;
                let rings_clone = Arc::clone(&sub.rings);
                Ok((
                    sub,
                    Some(Box::new(move || {
                        if let Ok(mut rings) = rings_clone.lock() {
                            rings.suspend();
                        }
                        dr.fetch_add(1, Ordering::AcqRel);
                    }) as Box<dyn FnOnce() + Send>),
                ))
            })
            .unwrap();
        assert!(lease.has_registered_diagnostics());

        ingest_cdp_event(
            &sub_lease.rings,
            "Runtime.consoleAPICalled",
            r#"{"type":"log","args":[{"value":"awake"}]}"#,
        );
        assert_eq!(sub_lease.rings.lock().unwrap().buffered_entry_count(), 1);

        // Hold an in-flight diagnostic operation while suspending: sleep defers until drop.
        let op = lease.begin_diagnostic_operation().unwrap();
        attachments.suspend_tab(&label);
        assert!(lease.has_registered_diagnostics());
        drop(op);
        assert!(!lease.has_registered_diagnostics());
        assert!(sub_lease.rings.lock().unwrap().is_suspended());
        assert_eq!(sub_lease.rings.lock().unwrap().buffered_entry_count(), 0);

        // Suspended rings ignore subsequent events without buffering.
        ingest_cdp_event(
            &sub_lease.rings,
            "Runtime.consoleAPICalled",
            r#"{"type":"log","args":[{"value":"hidden"}]}"#,
        );
        assert_eq!(sub_lease.rings.lock().unwrap().buffered_entry_count(), 0);

        // Attach a worker lane and unload the tab: releases worker, gate, lane, and subscriptions.
        let bscope = BrowserScope {
            session_id: "sess-1".into(),
            tab_id: cycle,
        };
        let port_handle = Arc::new(AtomicUsize::new(cycle as usize));
        lanes
            .get_or_try_insert(&bscope, &lease, || Ok(Arc::clone(&port_handle)))
            .unwrap();
        assert_eq!(lanes.len(), 1);

        attachments.unload_tab(&label);
        subs.detach(&label);
        assert_eq!(lanes.reap_inactive(), 1);
        assert!(lanes.is_empty());
        assert!(gate.is_unloaded());
        assert!(!gate.admit_frame());
        assert!(!lease.is_live());
        assert!(lease.diagnostic_scope().is_none());
        assert_eq!(
            lease.begin_diagnostic_operation().err(),
            Some(BrowserFailure::Denied)
        );
        assert_eq!(attachments.active_lease_count(), 0);
        assert_eq!(subs.active_tab_count(), 0);
    }

    assert_eq!(worker_releases.load(Ordering::Acquire), 6);
    assert_eq!(diag_releases.load(Ordering::Acquire), 6);
    assert_eq!(unregisters.load(Ordering::Acquire), 24);
}

#[test]
fn automation_and_download_queries_protect_active_hidden_tabs_and_clear_on_settlement() {
    let attachments = BrowserAttachments::default();
    let project = SageProjectId::parse("proj-protect").unwrap();
    let chat = SageChatId::new();

    // Agent-attached tab counts as active automation until taken over or unloaded.
    attachments
        .attach_agent(
            project.clone(),
            chat.clone(),
            "sess-a",
            "browser-10",
            "https://example.test/app",
            1,
        )
        .unwrap();
    assert!(attachments.has_active_automation_for_tab("browser-10"));
    assert!(attachments.has_live_lease_for_tab("browser-10"));

    assert!(attachments.take_over("browser-10"));
    assert!(!attachments.has_active_automation_for_tab("browser-10"));
    assert!(attachments.hand_back("browser-10"));
    assert!(attachments.has_active_automation_for_tab("browser-10"));

    attachments.unload_tab("browser-10");
    assert!(!attachments.has_active_automation_for_tab("browser-10"));
    assert!(!attachments.has_live_lease_for_tab("browser-10"));

    // User-attached tab only reports automation while authority, diagnostic op, or action is live.
    attachments
        .attach(
            project.clone(),
            chat.clone(),
            "browser-11",
            "https://example.test/user",
            1,
        )
        .unwrap();
    assert!(!attachments.has_active_automation_for_tab("browser-11"));
    {
        let _action = attachments.begin_agent_action("browser-11");
        assert!(attachments.has_active_automation_for_tab("browser-11"));
    }
    assert!(!attachments.has_active_automation_for_tab("browser-11"));

    // Active downloads protect their tab until completed or canceled.
    let mut downloads = DownloadRegistry::default();
    downloads.set_provenance("browser-11", NavigationProvenance::User);
    assert!(!downloads.has_active_downloads_for_tab("browser-11"));
    let dl_id = downloads
        .begin("browser-11", "https://example.test/file.zip", "file.zip")
        .unwrap();
    assert!(downloads.has_active_downloads_for_tab("browser-11"));
    assert_eq!(downloads.active_download_count_for_tab("browser-11"), 1);
    assert!(downloads.has_any_active_downloads());
    assert!(!downloads.has_active_downloads_for_tab("browser-12"));

    assert!(downloads.settle(dl_id, "completed"));
    assert!(!downloads.has_active_downloads_for_tab("browser-11"));
    assert!(!downloads.has_any_active_downloads());

    // Keep Mutex referenced cleanly when testing concurrent ring drops.
    let ring = Arc::new(Mutex::new(DiagnosticRings::default()));
    ring.lock().unwrap().suspend();
    assert!(ring.lock().unwrap().is_suspended());
}
