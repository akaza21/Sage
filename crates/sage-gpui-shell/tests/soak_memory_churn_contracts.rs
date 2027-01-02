//! Black-box `#1385` 30-cycle view-change + host-reconnect soak memory churn contract suite.
//!
//! Contracts locked in:
//! 1. `WorkbenchView::collect_owner_memory_stats` emits 100% of the canonical owners declared in
//!    `docs/performance/budgets.json["soak"]["trackedOwners"]` and reports 0 leaked subscriptions
//!    and 0 leaked jobs when settled.
//! 2. Running 30 full view-churn + split-chat + editor/diff/sleep + Git-ref + diagram/thumb +
//!    browser-lifecycle + remote-host disconnect/reconnect cycles stays within the `< 5%` settled
//!    cycle-10 vs cycle-30 growth budget with 0 leaked handles, descendants, jobs, or subscriptions.
//! 3. Real seeded-leak negative controls (both an explicit leaked owner and a tracked cache
//!    breaching the 5% settled growth ceiling) fail `evaluate_soak_growth` and attribute the exact
//!    leaking `suspect_owners`.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, TestAppContext, VisualTestContext, px, size};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_gpui_core::browser::{
    BrowserLifecyclePolicy, BrowserTabLifecycle, BrowserTabState, LifecycleAction,
    screencast_deliveries_while_frozen,
};
use sage_gpui_core::runtime::BackendRuntime;
use sage_gpui_core::state::WorkbenchState;
use sage_gpui_editor::editor::EditorView;
use sage_gpui_shell::shell::WorkbenchView;
use sage_host::share::SharedComputer;
use sage_host_protocol::id::{HostId, HostInstanceId};
use sage_host_protocol::route::{RouteKind, SshTarget};
use sage_host_runtime::backend::HostRunMode;
use sage_host_runtime::local_engine::LocalHostEngine;
use sage_remote_transport::TransportError;
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
};
use sage_repo_state::RefreshReason;
use sage_resource_monitor::{
    OwnerMemoryStat, OwnerRetentionClass, ProcessHealthSampler, evaluate_soak_growth,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostOsKind, RemoteHostRecord, RemoteHostRoute, RemoteHostSshTarget,
};

struct SoakIpcConnector {
    profile_dir: PathBuf,
}

impl TransportConnector for SoakIpcConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let dir = self.profile_dir.clone();
        Box::pin(async move {
            let stream = sage_host::ipc::connect_local(&dir).await.map_err(|e| {
                TransportError::Connect(sage_host_protocol::route::HostConnectError::Transport(
                    e.to_string(),
                ))
            })?;
            let (r, w) = tokio::io::split(stream);
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(r)),
                writer: Box::new(LengthPrefixedWriter(w)),
                route: RouteKind::DirectSsh {
                    target: SshTarget {
                        user: None,
                        host: "soak-ipc.local".into(),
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

fn remote_record(iid: HostInstanceId) -> RemoteHostRecord {
    RemoteHostRecord {
        host_id: iid.to_string(),
        display_name: "Soak Remote".into(),
        routes: vec![RemoteHostRoute::DirectSsh {
            target: RemoteHostSshTarget {
                user: None,
                host: "soak-ipc.local".into(),
                port: Some(22),
                identity_file: None,
                proxy_jump: None,
            },
        }],
        preferred_route_kind: Some("directSsh".into()),
        os_kind: Some(RemoteHostOsKind::Linux),
        arch: None,
        tailnet_name: None,
        always_on: false,
        auto_connect: false,
        idle_shutdown_policy: IdleShutdownPolicy::Exit30m,
        max_access_mode: SessionAccessMode::WorkspaceWrite,
        connect_timeout_secs: 30,
        last_seen_ms: None,
        cached_summary: None,
    }
}

fn git(repo: &Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .current_dir(repo)
            .args(args)
            .status()
            .expect("run git")
            .success()
    );
}

fn draw_and_park(vcx: &mut VisualTestContext) {
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    });
    vcx.run_until_parked();
}

fn settle_workbench(
    vcx: &mut VisualTestContext,
    state: &Entity<WorkbenchState>,
    editor_view: &Entity<EditorView>,
    rt: &BackendRuntime,
) {
    state.update(vcx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
    });
    editor_view.update(vcx, |e, cx| e.sleep_clean_views(cx));
    rt.shared_diff_cache().trim_on_sleep();
    rt.release_idle_voice_worker();
    for _ in 0..4 {
        vcx.executor().advance_clock(Duration::from_secs(5));
        draw_and_park(vcx);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[gpui::test]
fn thirty_cycle_view_change_and_host_reconnect_soak_churn_contract(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);

    let budgets: serde_json::Value =
        serde_json::from_str(include_str!("../../../docs/performance/budgets.json"))
            .expect("parse docs/performance/budgets.json");
    let soak_cfg = &budgets["soak"];
    let total_cycles = soak_cfg["cycles"].as_u64().unwrap() as usize;
    let baseline_cycle = soak_cfg["baselineCycle"].as_u64().unwrap() as usize;
    let comparison_cycle = soak_cfg["comparisonCycle"].as_u64().unwrap() as usize;
    let max_growth_pct = soak_cfg["maxSettledLiveByteGrowthPercent"]
        .as_f64()
        .unwrap();
    let expected_owners: Vec<String> = soak_cfg["trackedOwners"]
        .as_array()
        .expect("trackedOwners array")
        .iter()
        .map(|v| v.as_str().expect("owner string").to_owned())
        .collect();
    assert_eq!(total_cycles, 30);
    assert_eq!(baseline_cycle, 10);
    assert_eq!(comparison_cycle, 30);

    let base = TestTempDir::new("sage-soak-1385");
    let local_profile = base.join("local-profile");
    let local_repo = base.join("local-repo");
    let remote_profile = base.join("remote-profile");
    let remote_repo = base.join("remote-repo");
    fs::create_dir_all(&local_repo).unwrap();
    fs::create_dir_all(&remote_repo).unwrap();
    fs::write(local_repo.join("lib.rs"), "pub fn soak() -> u32 { 0 }\n").unwrap();
    git(&local_repo, &["init", "-b", "main"]);
    git(&local_repo, &["config", "user.name", "Sage"]);
    git(&local_repo, &["config", "user.email", "soak@sage.local"]);
    git(&local_repo, &["add", "."]);
    git(&local_repo, &["commit", "-m", "init"]);

    let rt = BackendRuntime::open_in(local_profile).unwrap();
    let cfg = BTreeMap::from([("workbench.startupEditor".into(), "none".into())]);
    rt.settings().set_editor_settings(&cfg).unwrap();
    let project = rt.create_project(&local_repo).unwrap().project.unwrap();
    let (pid, rid) = (project.id.clone(), project.roots[0].id.clone());
    let chats: Vec<String> = (0..4).map(|_| rt.create_chat(&pid).unwrap()).collect();

    // Real remote host (SharedComputer over IPC) for disconnect/reconnect churn.
    let far_engine =
        Arc::new(LocalHostEngine::open_in(remote_profile.clone(), HostRunMode::InProcess).unwrap());
    let far_pid = far_engine
        .create_project(&remote_repo)
        .unwrap()
        .project
        .unwrap()
        .id;
    let far_chat = far_engine.create_chat(&far_pid).unwrap();
    let far_iid = far_engine.host_instance_id();
    let far_bootstrap = far_engine.bootstrap().unwrap();
    let shared = rt
        .tokio_handle()
        .block_on(SharedComputer::start(Arc::clone(&far_engine)))
        .expect("start remote SharedComputer");
    let rec = remote_record(far_iid);
    rt.upsert_remote_host(rec.clone()).unwrap();

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let (shell, vcx): (_, &mut VisualTestContext) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    let editor_view: Entity<EditorView> = shell.read_with(vcx, |v, _| v.editor_view().clone());

    state.update(vcx, |s, cx| {
        s.complete_onboarding(cx);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.cache_remote_bootstrap(far_iid, &far_bootstrap);
    });
    draw_and_park(vcx);

    // Browser lifecycle simulator driven deterministically across all 30 cycles.
    let mut browser_lc = BrowserTabLifecycle::new(BrowserLifecyclePolicy {
        freeze_after: Duration::from_secs(2),
        unload_after_frozen: Duration::from_secs(10),
        max_frozen_tabs: 2,
        max_memory_bytes: 128 * 1024 * 1024,
        hover_prethaw_delay: Duration::from_millis(500),
    });
    let mut lc_clock = Instant::now();

    let mut sampler = ProcessHealthSampler::new();
    let mut baseline_snapshot: Option<(
        sage_resource_monitor::ProcessHealthSample,
        Vec<OwnerMemoryStat>,
    )> = None;
    let mut final_snapshot: Option<(
        sage_resource_monitor::ProcessHealthSample,
        Vec<OwnerMemoryStat>,
    )> = None;

    for cycle in 1..=total_cycles {
        // 1. Split chats & view switches (Surface -> Agent split -> Editor diff -> Agent).
        let primary = chats[cycle % chats.len()].clone();
        let secondary = chats[(cycle + 1) % chats.len()].clone();
        state.update(vcx, |s, cx| {
            s.set_window_mode(WorkbenchWindowMode::Surface, cx);
        });
        draw_and_park(vcx);

        state.update(vcx, |s, cx| {
            s.set_window_mode(WorkbenchWindowMode::Agent, cx);
            s.select_chat_in_project(&pid, primary.clone(), cx);
            s.open_chat_to_side_in_project(&pid, secondary.clone(), cx);
        });
        draw_and_park(vcx);

        // 2. Mutate repo file & open Editor diff tab, then close split & sleep clean views.
        fs::write(
            local_repo.join("lib.rs"),
            format!("pub fn soak() -> u32 {{ {cycle} }}\n"),
        )
        .unwrap();
        if cycle % 3 == 0 {
            rt.tokio_handle().block_on(
                rt.repo_state()
                    .refresh_and_wait(&pid, RefreshReason::UserRefresh),
            );
        }
        state.update(vcx, |s, cx| {
            s.set_window_mode(WorkbenchWindowMode::Editor, cx);
            s.open_diff_tab(
                ResourceRef {
                    root_id: rid.clone(),
                    relative_path: "lib.rs".into(),
                },
                cx,
            );
        });
        draw_and_park(vcx);

        state.update(vcx, |s, cx| {
            s.close_split_slot(&secondary, cx);
        });

        // 3. Browser lifecycle awake -> frozen -> unloaded churn.
        let tab_id = cycle as u64;
        browser_lc.register(tab_id, BrowserTabState::Unloaded);
        browser_lc.set_visible_tab(Some(tab_id), lc_clock);
        browser_lc.mark_awake(tab_id, lc_clock);
        lc_clock += Duration::from_secs(1);
        browser_lc.set_visible_tab(None, lc_clock);
        lc_clock += Duration::from_secs(3);
        let freeze_actions = browser_lc.tick(lc_clock, 0);
        assert!(freeze_actions.contains(&LifecycleAction::Freeze(tab_id)));
        lc_clock += Duration::from_secs(15);
        let unload_actions = browser_lc.tick(lc_clock, 0);
        assert!(unload_actions.contains(&LifecycleAction::Unload(tab_id)));
        browser_lc.remove(tab_id);
        assert_eq!(screencast_deliveries_while_frozen(), 0);

        // 4. Remote host connect -> remote chat load -> disconnect churn every 5 cycles.
        if cycle % 5 == 0 {
            let conn = Arc::new(SoakIpcConnector {
                profile_dir: remote_profile.clone(),
            });
            rt.tokio_handle()
                .block_on(rt.connect_test_remote_session(rec.clone(), conn))
                .expect("connect remote host");
            state.update(vcx, |s, cx| {
                s.switch_host(HostId::Remote(far_iid), cx);
                s.select_chat_in_project(&far_pid, far_chat.clone(), cx);
            });
            draw_and_park(vcx);

            state.update(vcx, |s, cx| {
                s.switch_host(HostId::Local, cx);
                s.select_chat_in_project(&pid, chats[0].clone(), cx);
            });
            rt.disconnect_remote_host(&far_iid.to_string())
                .expect("disconnect remote host");

            // Wait for daemon side to drop the disconnected IPC socket cleanly.
            let close_deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < close_deadline {
                if let Ok(status) = rt
                    .tokio_handle()
                    .block_on(sage_host::control::query_status(&remote_profile))
                    && status.connected_clients == 0
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            settle_workbench(vcx, &state, &editor_view, &rt);
        }

        if cycle == baseline_cycle || cycle == comparison_cycle {
            settle_workbench(vcx, &state, &editor_view, &rt);
            let owners = shell.read_with(vcx, |view, cx| view.collect_owner_memory_stats(cx));
            let present: HashSet<&str> = owners.iter().map(|s| s.owner_key.as_str()).collect();
            for req_key in &expected_owners {
                assert!(
                    present.contains(req_key.as_str()),
                    "cycle {cycle}: collect_owner_memory_stats missing budgets.json owner {req_key}"
                );
            }
            for stat in &owners {
                assert_eq!(
                    stat.active_subscriptions, 0,
                    "cycle {cycle}: healthy settled owner {} reported leaked active_subscriptions={}",
                    stat.owner_key, stat.active_subscriptions
                );
                assert_eq!(
                    stat.active_jobs, 0,
                    "cycle {cycle}: healthy settled owner {} reported leaked active_jobs={}",
                    stat.owner_key, stat.active_jobs
                );
            }
            let settle_deadline = Instant::now() + Duration::from_secs(1);
            let mut health = sampler.sample_current();
            while health.descendant_pids > 0 && Instant::now() < settle_deadline {
                std::thread::sleep(Duration::from_millis(25));
                draw_and_park(vcx);
                health = sampler.sample_current();
            }
            if cycle == baseline_cycle {
                baseline_snapshot = Some((health, owners));
            } else {
                final_snapshot = Some((health, owners));
            }
        }
    }

    let (health_10, owners_10) = baseline_snapshot.expect("cycle 10 baseline");
    let (health_30, owners_30) = final_snapshot.expect("cycle 30 comparison");

    let eval = evaluate_soak_growth(
        &health_10,
        &owners_10,
        &health_30,
        &owners_30,
        max_growth_pct,
    );
    assert!(
        eval.passed,
        "30-cycle soak failed budget: growth={:.2}% (max {:.2}%), handles_delta={}, descendants_delta={}, jobs={}, subs={}, suspects={:?}, fds={}",
        eval.growth_percent,
        eval.max_allowed_growth_percent,
        eval.leaked_handles_delta,
        eval.leaked_descendants_delta,
        eval.leaked_jobs,
        eval.leaked_subscriptions,
        eval.suspect_owners,
        fd_target_summary()
    );
    assert!(eval.growth_percent <= max_growth_pct);
    assert_eq!(eval.leaked_jobs, 0);
    assert_eq!(eval.leaked_subscriptions, 0);
    assert!(eval.suspect_owners.is_empty());

    // Negative control 1: seeded UnboundedOrLeakedOwner with leaked subscription must fail & attribute exact key.
    let mut leaked_owners = owners_30.clone();
    leaked_owners.push(OwnerMemoryStat {
        owner_key: "seeded.leaked_view".into(),
        class: OwnerRetentionClass::UnboundedOrLeakedOwner,
        live_bytes: 4 * 1024 * 1024,
        live_count: 30,
        cap_bytes: None,
        cap_count: None,
        active_jobs: 0,
        active_subscriptions: 1,
    });
    let neg_explicit = evaluate_soak_growth(
        &health_10,
        &owners_10,
        &health_30,
        &leaked_owners,
        max_growth_pct,
    );
    assert!(!neg_explicit.passed);
    assert_eq!(neg_explicit.leaked_subscriptions, 1);
    assert!(
        neg_explicit
            .suspect_owners
            .iter()
            .any(|s| s == "seeded.leaked_view"),
        "expected seeded.leaked_view in suspects: {:?}",
        neg_explicit.suspect_owners
    );

    // Negative control 2: tracked owner exceeding 5% settled live byte growth must fail & name the growing owner.
    let mut grown_owners = owners_30;
    let chat_pages = grown_owners
        .iter_mut()
        .find(|s| s.owner_key == "state.chat_pages")
        .expect("state.chat_pages owner");
    chat_pages.live_bytes = chat_pages.live_bytes.saturating_add(4 * 1024 * 1024);
    let neg_growth = evaluate_soak_growth(
        &health_10,
        &owners_10,
        &health_30,
        &grown_owners,
        max_growth_pct,
    );
    assert!(!neg_growth.passed);
    assert!(neg_growth.growth_percent > max_growth_pct);
    assert!(
        neg_growth
            .suspect_owners
            .iter()
            .any(|s| s == "state.chat_pages"),
        "expected state.chat_pages in growth suspects: {:?}",
        neg_growth.suspect_owners
    );

    rt.tokio_handle().block_on(shared.stop());
    far_engine.shutdown_blocking();
    rt.shutdown_background_workers();
}

fn fd_target_summary() -> String {
    #[cfg(target_os = "linux")]
    {
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        if let Ok(entries) = fs::read_dir("/proc/self/fd") {
            for entry in entries.flatten() {
                if let Ok(target) = fs::read_link(entry.path()) {
                    let s = target.to_string_lossy();
                    let kind = if let Some(pos) = s.find(':') {
                        s[..pos].to_owned()
                    } else if s.ends_with(".db") || s.ends_with("-wal") || s.ends_with("-shm") {
                        format!(
                            "sqlite:{}",
                            target.file_name().unwrap_or_default().to_string_lossy()
                        )
                    } else {
                        s.into_owned()
                    };
                    *counts.entry(kind).or_default() += 1;
                }
            }
        }
        format!("{counts:?}")
    }
    #[cfg(not(target_os = "linux"))]
    {
        String::from("n/a")
    }
}
