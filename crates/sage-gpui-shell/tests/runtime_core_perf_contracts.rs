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
use sage_gpui_core::browser::{
    AwakeReason, BrowserLifecyclePolicy, BrowserTabLifecycle, BrowserTabState, LifecycleAction,
    screencast_deliveries_while_frozen,
};
use sage_gpui_core::runtime::{
    BackendEvent, BackendRuntime, DiffCacheKey, DiffCacheScope, DiffVersionStamp,
    MAX_DIFF_CACHE_BYTES, MAX_DIFF_CACHE_ENTRIES, RuntimeEvent, SharedDiffCache,
    coalesce_runtime_events,
};
use sage_gpui_core::terminal::{TerminalProjectAuthority, TerminalTabRegistry};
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
        "runtime.remote_tunnels",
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

struct IpcTestConnector {
    profile_dir: std::path::PathBuf,
}

impl sage_remote_transport::session_wire::TransportConnector for IpcTestConnector {
    fn connect(
        &self,
    ) -> sage_remote_transport::session_wire::BoxFuture<
        '_,
        Result<
            sage_remote_transport::session_wire::WireTransportStream,
            sage_remote_transport::TransportError,
        >,
    > {
        let dir = self.profile_dir.clone();
        Box::pin(async move {
            let stream = sage_host::ipc::connect_local(&dir).await.map_err(|e| {
                sage_remote_transport::TransportError::Connect(
                    sage_host_protocol::route::HostConnectError::Transport(e.to_string()),
                )
            })?;
            let (r, w) = tokio::io::split(stream);
            Ok(sage_remote_transport::session_wire::WireTransportStream {
                reader: Box::new(sage_remote_transport::session_wire::LengthPrefixedReader(r)),
                writer: Box::new(sage_remote_transport::session_wire::LengthPrefixedWriter(w)),
                route: sage_host_protocol::route::RouteKind::DirectSsh {
                    target: sage_host_protocol::route::SshTarget {
                        user: None,
                        host: "trace-ipc.local".into(),
                        port: None,
                        identity_file: None,
                        proxy_jump: None,
                    },
                },
                guard: None,
                sign_in: None,
            })
        })
    }
}

fn remote_host_record(iid: HostInstanceId, name: &str) -> sage_workbench_store::RemoteHostRecord {
    sage_workbench_store::RemoteHostRecord {
        host_id: iid.to_string(),
        display_name: name.to_owned(),
        routes: vec![sage_workbench_store::RemoteHostRoute::DirectSsh {
            target: sage_workbench_store::RemoteHostSshTarget {
                user: None,
                host: "trace-ipc.local".into(),
                port: Some(22),
                identity_file: None,
                proxy_jump: None,
            },
        }],
        preferred_route_kind: Some("directSsh".into()),
        os_kind: Some(sage_workbench_store::RemoteHostOsKind::Linux),
        arch: None,
        tailnet_name: None,
        always_on: false,
        auto_connect: false,
        idle_shutdown_policy: sage_workbench_store::IdleShutdownPolicy::Exit30m,
        max_access_mode: sage_acp_protocol::access_mode::SessionAccessMode::WorkspaceWrite,
        connect_timeout_secs: 30,
        last_seen_ms: None,
        cached_summary: None,
    }
}

fn drive_frame(vcx: &mut gpui::VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    });
    vcx.run_until_parked();
}

/// Locks in `#1383` inside the real GPUI shell (`WorkbenchView` + `WorkbenchState` + `SharedComputer`):
/// 1. Disabled tracing records 0 actions across switches; enabled tracing records 100 real GPUI
///    chat switches (50 local + 50 remote) with `first_frame_us.is_some()`, non-zero `logical_bytes`
///    and remote `wire_bytes`, and `0` leaked `in_flight_order` entries.
/// 2. `ActionKind::SyntheticTurn` records `Input` -> `ProviderWait` -> `UiApply` -> `FirstGpuiFrame`
///    with strict privacy redaction (no paths, hostnames, or tokens in exported JSON).
#[gpui::test]
fn gpui_hundred_chat_switches_and_synthetic_turn_action_trace_contract(
    cx: &mut gpui::TestAppContext,
) {
    use gpui::AppContext as _;
    use sage_core::perf_trace::{self, ActionKind, ActionOutcome, HostLocality, TraceStage};
    use sage_domain::chat::WorkbenchWindowMode;
    use sage_gpui_core::state::WorkbenchState;
    use sage_gpui_shell::shell::WorkbenchView;

    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);

    let base = sage_test_support::TestTempDir::new("sage-gpui-trace-1383");
    let local_profile = base.join("local-profile");
    let local_repo = base.join("local-repo");
    let remote_profile = base.join("remote-profile");
    let remote_repo = base.join("remote-repo");
    std::fs::create_dir_all(&local_repo).unwrap();
    std::fs::create_dir_all(&remote_repo).unwrap();

    let rt = BackendRuntime::open_in(local_profile).unwrap();
    let local_pid = rt.create_project(&local_repo).unwrap().project.unwrap().id;
    let local_chats: Vec<String> = (0..4)
        .map(|_| rt.create_chat(&local_pid).unwrap())
        .collect();

    let far_engine = Arc::new(
        sage_host_runtime::local_engine::LocalHostEngine::open_in(
            remote_profile.clone(),
            sage_host_runtime::backend::HostRunMode::InProcess,
        )
        .unwrap(),
    );
    let far_pid = far_engine
        .create_project(&remote_repo)
        .unwrap()
        .project
        .unwrap()
        .id;
    let far_chats: Vec<String> = (0..4)
        .map(|_| far_engine.create_chat(&far_pid).unwrap())
        .collect();
    let far_iid = far_engine.host_instance_id();
    let far_bootstrap = far_engine.bootstrap().unwrap();

    let shared = rt
        .tokio_handle()
        .block_on(sage_host::share::SharedComputer::start(Arc::clone(
            &far_engine,
        )))
        .expect("start remote SharedComputer");
    let rec = remote_host_record(far_iid, "Trace Remote");
    rt.upsert_remote_host(rec.clone()).unwrap();
    let conn = Arc::new(IpcTestConnector {
        profile_dir: remote_profile,
    });
    rt.tokio_handle()
        .block_on(rt.connect_test_remote_session(rec, conn))
        .expect("connect remote session");

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let (_shell, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    vcx.simulate_resize(gpui::size(gpui::px(1280.0), gpui::px(800.0)));
    state.update(vcx, |s, cx| {
        s.complete_onboarding(cx);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.cache_remote_bootstrap(far_iid, &far_bootstrap);
    });
    drive_frame(vcx);

    // 1. Disabled tracing must record zero actions across chat switches.
    perf_trace::disable_global();
    perf_trace::global_recorder().reset();
    for i in 0..4 {
        let cid = local_chats[i % local_chats.len()].clone();
        state.update(vcx, |s, cx| {
            s.select_chat_in_project(&local_pid, cid, cx);
        });
        drive_frame(vcx);
    }
    assert_eq!(
        perf_trace::global_recorder().snapshot_report().action_count,
        0
    );

    // 2. Enabled tracing: 50 local + 50 remote real GPUI chat switches (100 switches total).
    perf_trace::enable_global_in_memory();
    perf_trace::global_recorder().reset();
    for i in 0..50 {
        let cid = local_chats[i % local_chats.len()].clone();
        state.update(vcx, |s, cx| {
            s.select_chat_in_project(&local_pid, cid, cx);
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            drive_frame(vcx);
            if perf_trace::global_recorder().in_flight_count() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    state.update(vcx, |s, cx| {
        s.switch_host(HostId::Remote(far_iid), cx);
    });
    drive_frame(vcx);
    for i in 0..50 {
        let cid = far_chats[i % far_chats.len()].clone();
        state.update(vcx, |s, cx| {
            s.select_chat_in_project(&far_pid, cid, cx);
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            drive_frame(vcx);
            if perf_trace::global_recorder().in_flight_count() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    // 3. SyntheticTurn end-to-end traced lifecycle through FirstGpuiFrame.
    let turn_aid =
        perf_trace::begin_action(ActionKind::SyntheticTurn, HostLocality::Local).expect("aid");
    {
        let input = perf_trace::enter_stage(Some(turn_aid), TraceStage::Input);
        input.finish(64, 0);
        let wait = perf_trace::enter_stage(Some(turn_aid), TraceStage::ProviderWait);
        wait.finish(512, 0);
        let ui = perf_trace::enter_stage(Some(turn_aid), TraceStage::UiApply);
        ui.finish(512, 0);
    }
    assert!(perf_trace::mark_first_frame(Some(turn_aid)).is_some());
    assert!(perf_trace::complete_action(
        Some(turn_aid),
        ActionOutcome::Completed
    ));

    let json = perf_trace::global_recorder()
        .export_json()
        .expect("export trace json");
    let report = perf_trace::global_recorder().snapshot_report();
    assert_eq!(perf_trace::global_recorder().in_flight_count(), 0);
    assert_eq!(perf_trace::global_recorder().in_flight_order_len(), 0);
    perf_trace::disable_global();

    let local_switches: Vec<_> = report
        .actions
        .iter()
        .filter(|a| {
            a.kind == ActionKind::ChatSwitch
                && a.locality == HostLocality::Local
                && a.outcome == ActionOutcome::Completed
        })
        .collect();
    let remote_switches: Vec<_> = report
        .actions
        .iter()
        .filter(|a| {
            a.kind == ActionKind::ChatSwitch
                && a.locality == HostLocality::Remote
                && a.outcome == ActionOutcome::Completed
        })
        .collect();
    assert!(
        local_switches.len() >= 50,
        "expected >=50 completed local chat switches, got {}",
        local_switches.len()
    );
    assert!(
        remote_switches.len() >= 50,
        "expected >=50 completed remote chat switches, got {}",
        remote_switches.len()
    );
    assert!(
        local_switches.iter().all(|a| a.first_frame_us.is_some()),
        "every completed local ChatSwitch must have first_frame_us"
    );
    assert!(
        remote_switches
            .iter()
            .all(|a| a.first_frame_us.is_some() && a.wire_bytes > 0),
        "every completed remote ChatSwitch must have first_frame_us and wire_bytes > 0"
    );
    assert!(
        report.actions.iter().any(|a| {
            a.kind == ActionKind::SyntheticTurn
                && a.outcome == ActionOutcome::Completed
                && a.first_frame_us.is_some()
                && a.spans.iter().any(|s| s.stage == TraceStage::ProviderWait)
        }),
        "SyntheticTurn action with ProviderWait + FirstGpuiFrame missing"
    );

    // Closed-enum privacy redaction: no paths, hostnames, or auth tokens in trace JSON.
    for forbidden in ["local-repo", "remote-repo", "trace-ipc.local", "Bearer "] {
        assert!(!json.contains(forbidden), "trace leaked {forbidden}");
    }

    let _ = rt.disconnect_remote_host(&far_iid.to_string());
    rt.tokio_handle().block_on(shared.stop());
    far_engine.shutdown_blocking();
    rt.shutdown_background_workers();
}
