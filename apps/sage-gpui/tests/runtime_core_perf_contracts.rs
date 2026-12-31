//! Black-box contract tests for `sage-gpui` runtime/core perf upgrades:
//! - `#1414` event coalescing & per-artifact invalidation preservation
//! - `#1433` `SharedDiffCache` byte/count caps, scope-aware invalidation, and `release_unused`
//! - `#1439` `BrowserTabLifecycle` download/automation protections and stats
//! - `#1438` `TerminalTabRegistry` host-isolated reaping
//! - `#1383` / `#1385` / `#1419` / `#1425` / `#1426` / `#1431` / `#1441` / `#1442` / `#1443`
//!   `BackendRuntime` startup, range-read cancellation, storage/thread/artifact facades, and bounded shutdown.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use sage_acp_protocol::contract::SageProjectId;
use sage_core::error::AppError;
use sage_domain::resource::ResourceRef;
use sage_gpui::browser::{
    AwakeReason, BrowserLifecyclePolicy, BrowserTabLifecycle, BrowserTabState, LifecycleAction,
    screencast_deliveries_while_frozen,
};
use sage_gpui::runtime::{
    BackendEvent, BackendRuntime, DiffCacheKey, DiffCacheScope, DiffVersionStamp,
    MAX_DIFF_CACHE_BYTES, MAX_DIFF_CACHE_ENTRIES, RuntimeEvent, SharedDiffCache,
    coalesce_runtime_events,
};
use sage_gpui::terminal::{TerminalProjectAuthority, TerminalTabRegistry};
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_lsp::{ServerId, ServerKey};
use sage_workbench_store::CleanupScope;

#[test]
fn event_coalescing_preserves_artifact_ids_and_non_coalescable_events() {
    let remote = HostId::Remote(HostInstanceId::new());
    let events = vec![
        RuntimeEvent::Host(HostEventEnvelope {
            host_id: HostId::Local,
            event: HostEvent::ProjectionChanged {
                project_id: "p1".into(),
                chat_id: "c1".into(),
            },
        }),
        RuntimeEvent::Host(HostEventEnvelope {
            host_id: HostId::Local,
            event: HostEvent::ProjectionChanged {
                project_id: "p1".into(),
                chat_id: "c1".into(),
            },
        }),
        RuntimeEvent::Local(BackendEvent::ArtifactsChanged {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            artifact_id: Some("a1".into()),
        }),
        RuntimeEvent::Local(BackendEvent::ArtifactsChanged {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            artifact_id: Some("a2".into()),
        }),
        RuntimeEvent::Local(BackendEvent::ArtifactsChanged {
            project_id: "p1".into(),
            chat_id: "c1".into(),
            artifact_id: Some("a1".into()),
        }),
        RuntimeEvent::Local(BackendEvent::Toast {
            message: "keep-me".into(),
            is_error: false,
        }),
        RuntimeEvent::Host(HostEventEnvelope {
            host_id: remote,
            event: HostEvent::ProjectionChanged {
                project_id: "p2".into(),
                chat_id: "c2".into(),
            },
        }),
        RuntimeEvent::Host(HostEventEnvelope {
            host_id: remote,
            event: HostEvent::Resync,
        }),
        RuntimeEvent::ConnectionChanged,
        RuntimeEvent::ConnectionChanged,
    ];

    let out = coalesce_runtime_events(events);
    let local_proj = out
        .iter()
        .filter(|e| {
            matches!(
                e,
                RuntimeEvent::Host(HostEventEnvelope {
                    host_id: HostId::Local,
                    event: HostEvent::ProjectionChanged { .. }
                })
            )
        })
        .count();
    assert_eq!(local_proj, 1);

    let artifact_ids: Vec<_> = out
        .iter()
        .filter_map(|e| match e {
            RuntimeEvent::Local(BackendEvent::ArtifactsChanged { artifact_id, .. }) => {
                artifact_id.clone()
            }
            _ => None,
        })
        .collect();
    assert_eq!(artifact_ids, vec!["a2".to_owned(), "a1".to_owned()]);

    // Remote ProjectionChanged superseded by trailing remote Resync.
    assert!(!out.iter().any(|e| matches!(
        e,
        RuntimeEvent::Host(HostEventEnvelope {
            host_id,
            event: HostEvent::ProjectionChanged { .. }
        }) if *host_id == remote
    )));
    assert_eq!(
        out.iter()
            .filter(|e| matches!(e, RuntimeEvent::ConnectionChanged))
            .count(),
        1
    );
    assert!(out.iter().any(|e| matches!(
        e,
        RuntimeEvent::Local(BackendEvent::Toast { message, .. }) if message == "keep-me"
    )));
}

#[test]
fn shared_diff_cache_bounds_scope_invalidation_and_release_unused() {
    let cache = SharedDiffCache::default();
    const { assert!(MAX_DIFF_CACHE_BYTES >= 16 * 1024 * 1024) };
    const { assert!(MAX_DIFF_CACHE_ENTRIES >= 32) };

    let res = |path: &str| ResourceRef {
        root_id: "r1".into(),
        relative_path: path.into(),
    };
    let stamp = DiffVersionStamp {
        git_revision: 1,
        editor_save_revision: 0,
        chat_scope: None,
    };

    let k_wt = DiffCacheKey {
        host: HostId::Local,
        project_id: "p1".into(),
        resource: res("src/a.rs"),
        scope: DiffCacheScope::WorkingTree,
        whole_file: false,
        version: stamp.clone(),
    };
    let k_commit = DiffCacheKey {
        host: HostId::Local,
        project_id: "p1".into(),
        resource: res("src/a.rs"),
        scope: DiffCacheScope::Commit("abc123".into()),
        whole_file: false,
        version: stamp.clone(),
    };
    let held_commit = Arc::new(String::from("commit-patch"));
    cache.insert(k_commit.clone(), Arc::clone(&held_commit), 1024);
    cache.insert(k_wt.clone(), Arc::new(String::from("wt-patch")), 1024);

    // Working-tree invalidation drops WorkingTree entry while preserving immutable Commit diff.
    cache.invalidate_resource(HostId::Local, "p1", &res("src/a.rs"));
    assert!(cache.get::<String>(&k_wt).is_none());
    assert!(cache.get::<String>(&k_commit).is_some());

    // Oversized single entry is skipped cleanly without evicting held entries.
    let k_huge = DiffCacheKey {
        host: HostId::Local,
        project_id: "p1".into(),
        resource: res("big.bin"),
        scope: DiffCacheScope::WorkingTree,
        whole_file: true,
        version: stamp.clone(),
    };
    cache.insert(
        k_huge.clone(),
        Arc::new(String::from("huge")),
        MAX_DIFF_CACHE_BYTES + 1,
    );
    assert!(cache.get::<String>(&k_huge).is_none());

    // release_unused keeps externally held Arc while reclaiming unreferenced cached entries.
    let k_unheld = DiffCacheKey {
        host: HostId::Local,
        project_id: "p1".into(),
        resource: res("src/b.rs"),
        scope: DiffCacheScope::WorkingTree,
        whole_file: false,
        version: stamp.clone(),
    };
    cache.insert(k_unheld.clone(), Arc::new(String::from("unheld")), 1024);
    cache.release_unused();
    assert!(cache.get::<String>(&k_unheld).is_none());
    assert!(cache.get::<String>(&k_commit).is_some());
    drop(held_commit);

    // Host invalidation clears all entries for that host.
    let remote = HostId::Remote(HostInstanceId::new());
    let k_rem = DiffCacheKey {
        host: remote,
        project_id: "p2".into(),
        resource: res("src/r.rs"),
        scope: DiffCacheScope::Commit("def456".into()),
        whole_file: false,
        version: stamp,
    };
    cache.insert(k_rem.clone(), Arc::new(String::from("remote")), 512);
    cache.invalidate_host(remote);
    assert!(cache.get::<String>(&k_rem).is_none());
}

#[test]
fn browser_lifecycle_protects_downloads_and_automation_until_cleared() {
    let policy = BrowserLifecyclePolicy {
        freeze_after: Duration::from_secs(2),
        unload_after_frozen: Duration::from_secs(60),
        max_frozen_tabs: 4,
        max_memory_bytes: 512 * 1024 * 1024,
        hover_prethaw_delay: Duration::from_millis(500),
    };
    let mut lc = BrowserTabLifecycle::new(policy);
    let t0 = Instant::now();
    lc.register(1, BrowserTabState::Unloaded);
    lc.set_visible_tab(Some(1), t0);
    lc.mark_awake(1, t0);
    lc.set_activity_protections(1, true, false, t0);
    assert_eq!(
        lc.awake_reasons(1),
        vec![AwakeReason::Visible, AwakeReason::ActiveDownload]
    );

    // Hiding while download is active must keep the tab Awake past freeze_after.
    lc.set_visible_tab(None, t0 + Duration::from_secs(1));
    assert!(lc.tick(t0 + Duration::from_secs(10), 0).is_empty());
    assert_eq!(lc.state(1), BrowserTabState::Awake);
    assert_eq!(lc.lifecycle_stats().protected_download_tabs, 1);

    // Switching protection to Automation also keeps it Awake.
    lc.set_activity_protections(1, false, true, t0 + Duration::from_secs(10));
    assert!(lc.tick(t0 + Duration::from_secs(20), 0).is_empty());
    assert_eq!(lc.awake_reasons(1), vec![AwakeReason::Automation]);

    // Clearing protections arms the freeze timer cleanly.
    lc.set_activity_protections(1, false, false, t0 + Duration::from_secs(20));
    let actions = lc.tick(t0 + Duration::from_secs(23), 0);
    assert_eq!(actions, vec![LifecycleAction::Freeze(1)]);
    assert_eq!(lc.state(1), BrowserTabState::Frozen);
    assert_eq!(lc.owner_memory_stat(4096).owner_key, "browser.tabs");
    assert_eq!(screencast_deliveries_while_frozen(), 0);
}

#[test]
fn terminal_registry_reaps_disconnected_remote_host_without_affecting_other_hosts() {
    let auth = TerminalProjectAuthority::new(Some("p-local"));
    let mut reg = TerminalTabRegistry::default();
    let local_scope = auth.current_scope().expect("local scope");
    let local_tab = reg.begin_spawn_for_host(HostId::Local, &local_scope, None);

    let host_a = HostId::Remote(HostInstanceId::new());
    let host_b = HostId::Remote(HostInstanceId::new());
    auth.sync_host_project(host_a, Some("p-a"));
    let scope_a = auth.current_scope().expect("scope a");
    let tab_a = reg.begin_spawn_for_host(host_a, &scope_a, None);

    auth.sync_host_project(host_b, Some("p-b"));
    let scope_b = auth.current_scope().expect("scope b");
    let tab_b = reg.begin_spawn_for_host(host_b, &scope_b, None);

    assert!(reg.tab_belongs_to(tab_a, host_a, "p-a"));
    let reaped = reg.reap_host(host_a);
    assert_eq!(reaped, vec![tab_a]);
    assert_eq!(reg.project_count_for_host(host_a, "p-a"), 0);
    assert_eq!(reg.project_count_for_host(HostId::Local, "p-local"), 1);
    assert_eq!(reg.project_count_for_host(host_b, "p-b"), 1);
    assert!(reg.tab_belongs_to(local_tab, HostId::Local, "p-local"));
    assert!(reg.tab_belongs_to(tab_b, host_b, "p-b"));
    let _ = SageProjectId::parse("p-local");
}

#[test]
fn backend_runtime_startup_facades_range_cancel_and_bounded_shutdown() {
    let profile = std::env::temp_dir().join(format!(
        "sage-runtime-core-perf-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&profile).expect("create temp profile");
    let rt = BackendRuntime::open_in(profile.clone()).expect("open runtime");

    // Zero eager voice/LSP child processes at startup (#1441, #1442).
    assert_eq!(rt.voice_loaded_model_id(), None);
    rt.release_idle_voice_worker();
    let key = ServerKey::new(&profile, ServerId::RustAnalyzer);
    assert!(!rt.lsp().is_server_live(&key));
    assert!(rt.lsp().server_sync_info(&key).is_none());

    // Structured owner memory stats (#1385).
    let stats = rt.runtime_owner_memory_stats();
    for expected in [
        "runtime.shared_diff_cache",
        "runtime.lsp_servers",
        "runtime.kept_reads",
        "runtime.remote_hosts_cache",
    ] {
        assert!(
            stats.iter().any(|s| s.owner_key == expected),
            "missing owner stat {expected}"
        );
    }

    // Range media guardrails & pre-cancelled chunk reader (#1419).
    let err = rt.read_artifact_blob_range("p1", &"0".repeat(64), "png", 0, 0);
    assert!(matches!(err, Err(AppError::InvalidRequest(_))));
    let cancelled = AtomicBool::new(true);
    let cancel_res =
        rt.read_artifact_blob_all_cancellable("p1", &"0".repeat(64), "png", &cancelled);
    assert!(matches!(cancel_res, Err(AppError::TaskInterrupted(_))));

    // Storage headroom, archived paging, cleanup preview, and paged thread queries (#1396, #1425, #1426, #1431).
    let headroom = rt.load_storage_headroom().expect("load headroom");
    assert!(headroom.chats_limit > 0);
    let archived = rt
        .page_archived_threads(None, None, None, 20)
        .expect("page archived");
    assert!(archived.items.is_empty());
    let previews = rt
        .preview_cleanup_across_projects(CleanupScope::Archived)
        .expect("preview cleanup");
    assert!(previews.is_empty());
    let threads = rt
        .list_threads_page_for_host(HostId::Local, None, None, Some(20))
        .expect("list threads page");
    assert!(threads.threads.is_empty());
    let batch = rt
        .load_thread_members_batch_for_host(HostId::Local, &[])
        .expect("batch members");
    assert!(batch.members.is_empty());

    // Bounded shutdown completes cleanly within 2 seconds (#1443).
    let start = Instant::now();
    let report = rt.shutdown_background_workers_within(Duration::from_secs(2));
    assert!(start.elapsed() < Duration::from_secs(2));
    assert!(!report.timed_out);

    let _ = std::fs::remove_dir_all(&profile);
}
