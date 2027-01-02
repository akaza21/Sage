//! Lean black-box contract tests for Milestone M3 (End-to-End Frontend Host Integration — R3).
//!
//! Contracts locked in:
//! 1. `HostRouter` routes `HostId::Local` vs unconnected `HostId::Remote` without escape hatches,
//!    `validate_desktop_external_url` enforces strict `http(s)` safety, and `Comparison::RemoteFile` holds `HostScoped<RemotePath>`.
//! 2. `WorkbenchState` isolates per-host workspaces across `switch_host` and routes background `HostEventEnvelope`s
//!    to inactive `HostWorkspaceMap` entries without mutating the active host.
//! 3. Surface host switchers (`surface-rail-device`, `now-host-switcher`, `"Add a computer…"` -> its form),
//!    `Grouping::Host` (`"By host"`), `HostFilter` (`threads-host`), and `SavedThreadView.host_filter` persistence work end-to-end.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::repeated_reads::{the_read, whole_answer};
use gpui::{AppContext as _, Modifiers, TestAppContext, VisualTestContext, px, size};
use sage_acp_protocol::access_mode::{AccessModeCapability, SessionAccessMode};
use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId, SageTurnId,
};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_acp_store::PENDING_CAPABILITIES_JSON;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::editor::BufferSnapshotRequest;
use sage_domain::harness::{HarnessDefinition, HarnessTransport};
use sage_domain::project::{AgentRailChat, BootstrapSnapshot, ProjectListItem, ProjectSummary};
use sage_domain::repository::ProjectRepositoryStatus;
use sage_domain::resource::ResourceRef;
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::event::{
    BrowserCommandOwner, BrowserTabLifecycleAction, HostBrowserCommand, HostBrowserRequest,
    HostBrowserScope, HostEvent, HostEventEnvelope,
};
use sage_host_protocol::frame::{HelperInTheWay, HostCapabilities, PROTOCOL_VERSION, WireFrame};
use sage_host_protocol::id::{
    HostId, HostInstanceId, HostScoped, RemoteArch, RemoteOsKind, RemotePath, RemoteServerKind,
};
use sage_host_protocol::route::RouteKind;
use sage_host_protocol::route::SshTarget;
use sage_host_protocol::route::{HostConnectError, HostConnectionState};
use sage_host_protocol::rpc::{
    BrowserTabSyncEvent, HostBrowserFailure, HostBrowserResultData, HostRequest, HostResponse,
    HostRpcError, RemoteBrowserTabState, ResyncSnapshot, SessionOpRequest, WorkspaceOpRequest,
};
use sage_host_runtime::LocalHostEngine;
use sage_remote_transport::TransportError;
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
};
use sage_remote_transport::ssh_transport::{read_ssh_wire_frame, write_ssh_wire_frame};
use sage_remote_transport::tailscale_transport::PairedHostCredential;
use sage_repo_state::RefreshReason;
use sage_workbench_store::{
    CleanupScope, IdleShutdownPolicy, RemoteHostOsKind, RemoteHostRecord, RemoteHostRoute,
    RemoteHostSshTarget, SavedThreadView,
};
use tokio::sync::watch;
use uuid::Uuid;

use sage_gpui_core::runtime::{BackendEvent, BackendRuntime, RuntimeEvent};
use sage_gpui_core::state::{
    Comparison, EditorRailTab, MessageAction, NEW_THREAD_KEY, PendingSendTurn, PermissionTarget,
    RightPaneLens, SettingsSection, SurfacePage, WorkbenchState, validate_desktop_external_url,
};
use sage_gpui_core::theme::SagePalette;
use sage_gpui_core::ui::{ComputerStatus, Status};
use sage_gpui_shell::settings::SettingsView;
use sage_gpui_shell::shell::{WorkbenchView, register_keybindings};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-m3-{tag}-{}", Uuid::new_v4()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

struct RuntimeGuard(BackendRuntime, PathBuf);
impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        self.0.shutdown_background_workers();
        let _ = fs::remove_dir_all(&self.1);
    }
}

fn sample_record(iid: HostInstanceId, name: &str) -> RemoteHostRecord {
    RemoteHostRecord {
        host_id: iid.to_string(),
        display_name: name.to_owned(),
        routes: vec![RemoteHostRoute::DirectSsh {
            target: RemoteHostSshTarget {
                user: Some("dev".into()),
                host: "build.internal".into(),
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

#[test]
fn pairing_a_saved_computer_adds_only_the_address() {
    let dir = temp_dir("pairing");
    let rt = BackendRuntime::open_in(dir.clone()).unwrap();
    let _guard = RuntimeGuard(rt.clone(), dir);
    let iid = HostInstanceId::new();
    let saved = rt
        .upsert_remote_host(sample_record(iid, "My name for it"))
        .unwrap();
    for port in [443, 8443] {
        let wss_url = format!("wss://box.example.ts.net:{port}");
        let paired = rt
            .save_paired_computer(PairedHostCredential {
                host_id: iid,
                wss_url: wss_url.clone(),
                host_name: "box".into(),
                os: RemoteOsKind::Linux,
                arch: RemoteArch::X86_64,
                token: "token".into(),
                tailnet_name: None,
            })
            .unwrap();
        let address = RemoteHostRoute::TailscaleServeWss { url: wss_url };
        let expected = RemoteHostRecord {
            routes: vec![address, saved.routes[0].clone()],
            arch: paired.arch,
            last_seen_ms: paired.last_seen_ms,
            ..saved.clone()
        };
        assert_eq!(paired, expected);
    }
}

#[test]
fn host_router_and_url_validation_contracts() {
    let dir = temp_dir("router");
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);

    let snap = rt.create_project(&repo).expect("create project");
    let proj = snap.project.expect("project summary");
    let cid = rt.create_chat(&proj.id).expect("create chat");

    assert!(rt.bootstrap_for_host(HostId::Local).is_ok());
    assert!(
        rt.list_threads_for_host(HostId::Local, None)
            .expect("list local")
            .iter()
            .any(|t| t.thread_id == cid)
    );
    assert!(
        rt.load_chat_page_with_cursor_for_host(HostId::Local, &proj.id, &cid, None)
            .is_ok()
    );
    assert_eq!(rt.stale_chat_count(CleanupScope::Project).unwrap(), 1);
    assert_eq!(rt.active_terminal_count(), 0);
    assert!(
        rt.project_root_display_dir(HostId::Local, &proj.id)
            .is_some()
    );
    assert!(!rt.is_repo_refreshing(HostId::Local, &proj.id));

    let remote = HostId::Remote(HostInstanceId::new());
    assert!(rt.bootstrap_for_host(remote).is_err());
    assert!(
        rt.load_chat_page_with_cursor_for_host(remote, &proj.id, &cid, None)
            .is_err()
    );
    assert!(rt.project_root_display_dir(remote, &proj.id).is_none());

    let long_url = format!("https://example.com/{}", "a".repeat(2040));
    let url_cases = [
        ("https://example.com/docs?a=1", true),
        ("http://localhost:3000/app", true),
        ("https://user:pass@example.com/", false),
        ("file:///etc/passwd", false),
        ("javascript:alert(1)", false),
        ("https://example.com/a\nb", false),
        (long_url.as_str(), false),
    ];
    for (raw, want_ok) in url_cases {
        assert_eq!(
            validate_desktop_external_url(raw).is_ok(),
            want_ok,
            "url case: {raw}"
        );
    }

    let local_cmp = Comparison::File(PathBuf::from("src/lib.rs"));
    let remote_cmp = Comparison::RemoteFile(HostScoped::new(
        remote,
        RemotePath::new("/repo/src/lib.rs").expect("valid remote path"),
    ));
    assert_ne!(local_cmp, remote_cmp);
}

#[gpui::test]
fn workbench_host_scoping_and_background_events_contract(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let dir = temp_dir("scoping");
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);

    let iid = HostInstanceId::new();
    let remote = HostId::Remote(iid);
    rt.upsert_remote_host(sample_record(iid, "Build Box"))
        .expect("upsert host");
    rt.create_project(&repo).expect("create project");

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        assert_eq!(s.active_host_id(), HostId::Local);
        assert_eq!(s.active_host_os(), sage_host_runtime::current_os_kind());
        assert_eq!(s.host_display_name(&remote), "Build Box");
        assert!(!s.projects.is_empty());
        let local_proj = s.projects[0].id.clone();

        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::ProjectionChanged {
                    project_id: "p-rem".into(),
                    chat_id: "c-rem".into(),
                },
            },
            cx,
        );
        assert_eq!(s.active_host_id(), HostId::Local);
        assert_eq!(s.projects[0].id, local_proj);

        s.switch_host(remote, cx);
        assert_eq!(s.active_host_id(), remote);
        assert_eq!(s.active_host_os(), RemoteOsKind::Linux);
        assert!(s.projects.is_empty());

        s.switch_host(HostId::Local, cx);
        assert_eq!(s.active_host_id(), HostId::Local);
        assert_eq!(s.projects[0].id, local_proj);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn surface_host_switchers_grouping_and_saved_view_contracts(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let dir = temp_dir("surface");
    let repo = dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);

    let snap = rt.create_project(&repo).expect("create project");
    let proj = snap.project.expect("project");
    let local_cid = rt.create_chat(&proj.id).expect("create chat");
    rt.rename_chat(&proj.id, &local_cid, "Local Build")
        .expect("rename chat");
    let iid = HostInstanceId::new();
    let remote = HostId::Remote(iid);
    rt.upsert_remote_host(sample_record(iid, "GPU Node"))
        .expect("upsert host");

    let saved_view = SavedThreadView {
        name: "GPU Threads".into(),
        status: "All".into(),
        project: None,
        host_filter: Some(iid.to_string()),
        query: String::new(),
        layout: "By host".into(),
        has_pull_request: false,
    };
    rt.settings()
        .save_thread_view(&saved_view)
        .expect("save view");
    let reloaded = rt.settings().saved_thread_views().expect("reload");
    assert_eq!(
        reloaded[0].host_filter.as_deref(),
        Some(iid.to_string().as_str())
    );

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let (_view, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    let settle = |vcx: &mut gpui::VisualTestContext| {
        for _ in 0..3 {
            vcx.update(|w, cx| w.draw(cx).clear(cx));
            vcx.run_until_parked();
        }
    };
    let click = |vcx: &mut gpui::VisualTestContext, sel: &'static str| {
        let pt = vcx.debug_bounds(sel).expect(sel).center();
        vcx.simulate_click(pt, Modifiers::default());
        settle(vcx);
    };
    state.update(vcx, |s, cx| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(
            iid,
            &BootstrapSnapshot {
                projects: vec![ProjectListItem {
                    id: "rem-p1".into(),
                    name: "Remote Repo".into(),
                    parent_path: None,
                    root_count: 1,
                    last_opened_at: 2_000,
                    worktree_deleted: false,
                    rail_chats: vec![AgentRailChat {
                        id: "rem-chat-1".into(),
                        title: "Remote Build".into(),
                        pinned: false,
                        position: 0,
                        status: None,
                        updated_at: Some(2_000),
                        finished_at: Some(2_000),
                        last_binding_id: None,
                        active_subagent_count: 0,
                        parent_chat_id: None,
                    }],
                    rail_archived: Vec::new(),
                }],
                ..BootstrapSnapshot::default()
            },
        );
        s.pending_send_turns.insert(
            "pending-1".into(),
            PendingSendTurn {
                prompt_text: "Check remote build".into(),
                display_text: "Check remote build".into(),
                images: Vec::new(),
                started_at: std::time::Instant::now(),
                created_at_ms: 1_000,
                client_intent_id: "intent-1".into(),
                sending: true,
                baseline_turn_count: 0,
                baseline_latest_turn_id: None,
            },
        );
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
        s.open_surface_page(SurfacePage::Now, cx);
    });
    settle(vcx);
    assert!(vcx.debug_bounds("surface-rail-device").is_some());
    assert!(vcx.debug_bounds("now-host-switcher").is_some());

    // Host switcher popover -> "Add a computer…" opens RemoteHosts directly into its form.
    click(vcx, "surface-rail-device");
    click(vcx, "surface-rail-host-add-host");
    state.read_with(vcx, |s, _| {
        assert_eq!(s.surface_page, SurfacePage::Settings);
        assert_eq!(
            s.requested_settings_section,
            Some(SettingsSection::RemoteHosts)
        );
    });
    assert!(vcx.debug_bounds("remote-form-save").is_some());

    // Surface Threads: multi-host rows, HostFilter menu, and Grouping::Host ("By host") lanes.
    state.update(vcx, |s, cx| s.open_surface_page(SurfacePage::Threads, cx));
    settle(vcx);
    vcx.executor().advance_clock(Duration::from_secs(1));
    settle(vcx);
    state.read_with(vcx, |s, _| {
        let rows = s.thread_list().rows();
        let summary: Vec<_> = rows
            .iter()
            .map(|r| (&r.thread.thread_id, r.host_id, s.is_row_offline_cached(r)))
            .collect();
        assert!(
            rows.iter()
                .any(|r| r.thread.thread_id == local_cid && r.host_id == HostId::Local),
            "missing local {local_cid} in {summary:?}"
        );
        assert!(
            rows.iter().any(|r| r.thread.thread_id == "rem-chat-1"
                && r.host_id == remote
                && s.is_row_offline_cached(r)),
            "missing remote {remote} in {summary:?}; records={:?}; cached_keys={:?}",
            s.hosts
                .records
                .iter()
                .map(|r| &r.host_id)
                .collect::<Vec<_>>(),
            s.hosts.cached_threads.keys().collect::<Vec<_>>()
        );
    });

    click(vcx, "threads-host");
    assert!(vcx.debug_bounds("threads-host-all").is_some());
    assert!(vcx.debug_bounds("threads-host-local").is_some());

    click(vcx, "threads-as-board");
    assert!(vcx.debug_bounds("lane-Not loaded").is_some());
    click(vcx, "threads-grouping");
    click(vcx, "threads-grouping-By host");
    assert!(vcx.debug_bounds("lane-host-local").is_some());
    let remote_lane: &'static str = format!("lane-host-{remote}").leak();
    assert!(vcx.debug_bounds(remote_lane).is_some());

    // The filter on Projects shows one computer alone.
    state.update(vcx, |s, cx| s.open_surface_page(SurfacePage::Projects, cx));
    settle(vcx);
    let project_row: &'static str = format!("surface-new-{}", proj.id).leak();
    let only_remote: &'static str = format!("projects-host-{remote}").leak();
    assert!(vcx.debug_bounds(project_row).is_some());
    click(vcx, "projects-host");
    click(vcx, only_remote);
    assert!(vcx.debug_bounds(project_row).is_none());

    // Recents can show one computer alone too.
    state.update(vcx, |s, cx| s.open_surface_page(SurfacePage::Recents, cx));
    settle(vcx);
    let local_row: &'static str = format!("surface-pin-{local_cid}").leak();
    assert!(vcx.debug_bounds(local_row).is_some());
    click(vcx, "recents-host");
    click(vcx, format!("recents-host-{remote}").leak());
    assert!(vcx.debug_bounds(local_row).is_none());
    assert!(vcx.debug_bounds("surface-pin-rem-chat-1").is_some());
}

#[gpui::test]
fn now_can_leave_out_the_other_computers(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let computers = two_computers(&[]);
    let rt = &computers.rt;
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let (_view, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    state.update(vcx, |s, cx| {
        s.refresh_host_registry();
        s.apply_remote_resync_snapshot(computers.iid, computers.snap.clone(), cx);
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
        s.open_surface_page(SurfacePage::Now, cx);
    });
    let settle = |vcx: &mut gpui::VisualTestContext| {
        for _ in 0..40 {
            let_time_pass(vcx);
            vcx.update(|w, cx| w.draw(cx).clear(cx));
        }
    };
    let toggle = |vcx: &mut gpui::VisualTestContext| {
        let button = vcx.debug_bounds("now-only-computer").unwrap().center();
        vcx.simulate_click(button, Modifiers::default());
        settle(vcx);
    };
    settle(vcx);
    toggle(vcx);
    toggle(vcx);

    let here = rt.create_chat(&computers.project).unwrap();
    seed_turn(rt, &computers.project, &here, "second-acp", "running");
    state.update(vcx, |s, cx| {
        s.retry_bootstrap_for_active_host(cx);
        s.ensure_thread_list(cx);
    });
    settle(vcx);
    for shows_only_the_one_here in [false, true, false] {
        let only = vcx.debug_bounds("now-only-thread").is_some();
        assert_eq!(only, shows_only_the_one_here);
        toggle(vcx);
    }

    state.update(vcx, |s, cx| {
        let mut nothing_there = computers.snap.clone();
        nothing_there.bootstrap.projects.clear();
        nothing_there.bootstrap.unscoped_chats.clear();
        s.switch_host(HostId::Remote(computers.iid), cx);
        s.apply_remote_resync_snapshot(computers.iid, nothing_there, cx);
        assert!(s.bootstrap_loaded && s.has_threads());
    });
}

#[gpui::test]
fn an_overloaded_computer_says_so_until_it_is_calm(cx: &mut TestAppContext) {
    let computers = two_computers(&[]);
    let far = HostId::Remote(computers.iid);
    let state = cx.new(|_| WorkbenchState::new(computers.rt.clone()));
    let label_after = |cx: &mut TestAppContext, is_low_on_memory, is_overloaded| {
        state.update(cx, |s, cx| {
            s.refresh_host_registry();
            let event = HostEvent::ComputerLoad {
                is_low_on_memory,
                is_overloaded,
            };
            s.handle_host_event_envelope(
                HostEventEnvelope {
                    host_id: far,
                    event,
                },
                cx,
            );
            let label = ComputerStatus::named(s, &far, &SagePalette::dark()).1;
            (label, s.toasts.len())
        })
    };
    let (name, _) = label_after(cx, false, false);
    assert_eq!(
        label_after(cx, true, true),
        (format!("{name} · Low on memory"), 1)
    );
    assert_eq!(label_after(cx, true, false).1, 1);
    let seen = state.read_with(cx, |s, _| s.hosts.hosts_revision);
    assert_eq!(
        label_after(cx, false, true),
        (format!("{name} · Overloaded"), 1)
    );
    assert_ne!(state.read_with(cx, |s, _| s.hosts.hosts_revision), seen);
    assert_eq!(label_after(cx, false, false).0, name);
    assert_eq!(label_after(cx, true, false).1, 1, "it is said once");
}

fn agent(id: &str, binding_id: &str) -> HarnessDefinition {
    HarnessDefinition {
        id: id.into(),
        name: id.into(),
        description: "Test agent".into(),
        install_state: "available".into(),
        source: "builtin".into(),
        transport: HarnessTransport::Acp,
        binding_id: Some(binding_id.into()),
        account_model_discovery: false,
        access_modes: Vec::new(),
        version: None,
        version_checking: false,
        bound_version: None,
        characterisation: None,
        unavailable_reason: None,
        sign_in: None,
        brand: None,
        update: None,
        latest_version: None,
        requires_project_root: false,
        resolved_path: None,
        binary_source: None,
        install_command: None,
        update_command: None,
        minimum_version: None,
        config_dir_env_var: None,
    }
}

struct MockRemoteConnector {
    host_id: HostInstanceId,
    recorded: Arc<Mutex<Vec<HostRequest>>>,
    snap: ResyncSnapshot,
    active_tabs: Arc<Mutex<Vec<RemoteBrowserTabState>>>,
    engine: Option<Arc<LocalHostEngine>>,
    failing_reads: Arc<AtomicUsize>,
    online: watch::Sender<bool>,
}

impl TransportConnector for MockRemoteConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let host_id = self.host_id;
        let recorded = Arc::clone(&self.recorded);
        let snap = self.snap.clone();
        let active_tabs = Arc::clone(&self.active_tabs);
        let engine = self.engine.clone();
        let failing_reads = Arc::clone(&self.failing_reads);
        let mut online = self.online.subscribe();
        Box::pin(async move {
            let _ = online.wait_for(|online| *online).await;
            let (client_io, server_io) = tokio::io::duplex(256 * 1024);
            let (mut sr, sw) = tokio::io::split(server_io);
            let sw = Arc::new(tokio::sync::Mutex::new(sw));
            tokio::spawn(async move {
                let mut asm = FramePartAssembler::default();
                let Some(WireFrame::Hello { .. }) =
                    read_ssh_wire_frame(&mut sr, &mut asm).await.ok().flatten()
                else {
                    return;
                };
                let ack = WireFrame::HelloAck {
                    protocol_version: PROTOCOL_VERSION,
                    host_id,
                    event_log_id: snap.event_log_id,
                    host_name: "remote-box".into(),
                    os: RemoteOsKind::Linux,
                    arch: RemoteArch::X86_64,
                    always_on: true,
                    daemon_owned_by_us: true,
                    host_version: "0.1.0".into(),
                    daemon_pid: 1,
                    remote_server_kind: RemoteServerKind::Daemon,
                    capabilities: HostCapabilities {
                        browser_mcp: true,
                        agent_login: engine.is_some(),
                        ..Default::default()
                    },
                    resume_event_seq: 0,
                    replay_available: true,
                };
                let _ = write_ssh_wire_frame(&mut *sw.lock().await, &ack, true).await;
                loop {
                    let frame = tokio::select! {
                        frame = read_ssh_wire_frame(&mut sr, &mut asm) => frame,
                        _ = online.wait_for(|online| !online) => return,
                    };
                    let Ok(Some(frame)) = frame else {
                        return;
                    };
                    match frame {
                        WireFrame::Ping { nonce } => {
                            let _ = write_ssh_wire_frame(
                                &mut *sw.lock().await,
                                &WireFrame::Pong { nonce },
                                true,
                            )
                            .await;
                        }
                        WireFrame::RpcRequest {
                            req_id, payload, ..
                        } => {
                            recorded.lock().unwrap().push(payload.clone());
                            let (is_repeated, payload) = the_read(payload);
                            if let Some(engine) = engine.clone()
                                && let HostRequest::SessionOp(
                                    SessionOpRequest::FinishHarnessLogin { .. },
                                ) = &payload
                            {
                                let sw = Arc::clone(&sw);
                                tokio::spawn(async move {
                                    let result = engine.dispatch("this-computer", payload).await;
                                    let answer = WireFrame::RpcResponse {
                                        req_id,
                                        result,
                                        trace_spans: None,
                                    };
                                    let mut sw = sw.lock().await;
                                    let _ = write_ssh_wire_frame(&mut *sw, &answer, true).await;
                                });
                                continue;
                            }
                            let res = match payload {
                                HostRequest::ResyncSnapshot { .. } => {
                                    let mut out = snap.clone();
                                    out.active_browser_tabs = active_tabs.lock().unwrap().clone();
                                    if let Some(engine) = &engine {
                                        let now = engine
                                            .dispatch("this-computer", HostRequest::Bootstrap)
                                            .await;
                                        let Ok(HostResponse::Bootstrap(now)) = now else {
                                            panic!("the remote lists its chats");
                                        };
                                        out.bootstrap = *now;
                                        if let Ok(HostResponse::OpenRequests(reqs)) = engine
                                            .dispatch(
                                                "this-computer",
                                                HostRequest::ListOpenRequests,
                                            )
                                            .await
                                        {
                                            out.open_requests = reqs;
                                        }
                                    }
                                    Ok(HostResponse::ResyncSnapshot(Box::new(out)))
                                }
                                HostRequest::LoadThreadMembers { .. }
                                | HostRequest::WorkspaceOp(
                                    WorkspaceOpRequest::EditorOpen { .. }
                                    | WorkspaceOpRequest::EditorFileOnDisk { .. },
                                ) if (failing_reads.fetch_update(Relaxed, Relaxed, |left| {
                                    left.checked_sub(1)
                                }))
                                .is_ok() =>
                                {
                                    Err(HostRpcError::HostBusy {
                                        message: "busy".into(),
                                    })
                                }
                                HostRequest::SendPrompt {
                                    client_intent_id, ..
                                } => Ok(HostResponse::TurnDispatched {
                                    client_intent_id,
                                    already_recorded: false,
                                }),
                                HostRequest::ResolvePermission { request_id, .. } => {
                                    Ok(HostResponse::PermissionResolved {
                                        request_id,
                                        already_resolved: false,
                                    })
                                }
                                HostRequest::ListOpenRequests if engine.is_none() => {
                                    Ok(HostResponse::OpenRequests(vec![]))
                                }
                                HostRequest::GracefulStop { force: false } => {
                                    Err(HostRpcError::HostBusy {
                                        message: "in use".into(),
                                    })
                                }
                                HostRequest::GracefulStop { force: true } => Ok(HostResponse::Ack),
                                other => match &engine {
                                    Some(engine) => engine.dispatch("this-computer", other).await,
                                    None => Ok(HostResponse::Ack),
                                },
                            };
                            let _ = write_ssh_wire_frame(
                                &mut *sw.lock().await,
                                &WireFrame::RpcResponse {
                                    req_id,
                                    result: whole_answer(is_repeated, res),
                                    trace_spans: None,
                                },
                                true,
                            )
                            .await;
                        }
                        _ => {}
                    }
                }
            });
            let (cr, cw) = tokio::io::split(client_io);
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(cr)),
                writer: Box::new(LengthPrefixedWriter(cw)),
                route: RouteKind::DirectSsh {
                    target: SshTarget::new(None, "build.internal", None, None, None).unwrap(),
                },
                guard: None,
                sign_in: None,
            })
        })
    }
}

#[gpui::test]
fn connected_remote_prompt_permission_and_browser_mcp_contracts(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let dir = temp_dir("connected-remote");
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);

    let iid = HostInstanceId::new();
    let remote = HostId::Remote(iid);
    let rec = sample_record(iid, "Remote Node");
    rt.upsert_remote_host(rec.clone()).expect("upsert");

    let recorded = Arc::new(Mutex::new(Vec::new()));
    let active_tabs = Arc::new(Mutex::new(Vec::new()));
    let pid = SageProjectId::parse("rem-p1").unwrap();
    let cid = SageChatId::parse("rem-c1").unwrap();
    let snap = ResyncSnapshot {
        bootstrap: BootstrapSnapshot {
            projects: vec![ProjectListItem {
                id: "rem-p1".into(),
                name: "Remote Repo".into(),
                parent_path: None,
                root_count: 1,
                last_opened_at: 1000,
                worktree_deleted: false,
                rail_chats: vec![AgentRailChat {
                    id: "rem-c1".into(),
                    title: "Remote Chat".into(),
                    pinned: false,
                    position: 0,
                    status: None,
                    updated_at: Some(1000),
                    finished_at: None,
                    last_binding_id: Some("codex-acp".into()),
                    active_subagent_count: 0,
                    parent_chat_id: None,
                }],
                rail_archived: Vec::new(),
            }],
            project: Some(ProjectSummary {
                is_internal: false,
                id: "rem-p1".into(),
                name: "Remote Repo".into(),
                roots: Vec::new(),
            }),
            active_tab_id: Some("rem-c1".into()),
            selected_harness_id: Some("codex".into()),
            ..BootstrapSnapshot::default()
        },
        open_requests: Vec::new(),
        visible_pages: Vec::new(),
        harnesses: vec![agent("codex", "codex-acp")],
        repo_state: None,
        active_browser_tabs: Vec::new(),
        event_log_id: Uuid::new_v4(),
        event_seq: 1,
    };
    let conn = Arc::new(MockRemoteConnector {
        host_id: iid,
        recorded: Arc::clone(&recorded),
        snap,
        active_tabs,
        engine: None,
        failing_reads: Arc::default(),
        online: watch::Sender::new(true),
    });
    rt.tokio_handle()
        .block_on(rt.connect_test_remote_session(rec, conn))
        .expect("connect test remote");

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.switch_host(remote, cx);
    });
    let pump_until = |cx: &mut TestAppContext,
                      mut cond: Box<dyn FnMut(&mut TestAppContext) -> bool>| {
        for _ in 0..200 {
            cx.run_until_parked();
            if cond(cx) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let s_ref = state.clone();
    pump_until(
        cx,
        Box::new(move |cx| s_ref.read_with(cx, |s, _| !s.harnesses.is_empty())),
    );

    let owner = BrowserCommandOwner {
        client_id: rt.remote_client_id().to_owned(),
        project_id: pid.clone(),
        chat_id: cid.clone(),
        session_id: SageAgentSessionId::parse("sess-1").unwrap(),
        turn_id: SageTurnId::parse("turn-1").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    state.update(cx, |s, cx| {
        assert_eq!(s.active_host_id(), remote);
        assert_eq!(s.harnesses.len(), 1);
        assert!(!s.has_sign_in_window("codex"), "an older helper has none");
        s.select_access_mode_for_chat("rem-c1", Some(SessionAccessMode::Ask), cx);
        s.dispatch_prompt_to_chat(Some("rem-c1".into()), "hello remote".into(), false, cx)
            .expect("remote dispatch");

        let target = PermissionTarget {
            left_open: None,
            owner: sage_acp_protocol::scheduler::RuntimeOwner {
                project_id: pid,
                chat_id: cid,
                session_id: owner.session_id.clone(),
                runtime_epoch: RuntimeEpoch::new(1).unwrap(),
            },
            turn_id: owner.turn_id.clone(),
            request_id: SageServerRequestId::parse("req-1").unwrap(),
            accepts_deny_reason: false,
            is_plan_approval: false,
        };
        s.answer_request(&target, PermissionDecision::AllowOnce, None, cx);

        let desk_tab = s
            .open_new_browser_tab(Some("https://example.com/app".into()), cx)
            .expect("open desktop tab");
        s.take_over_remote_browser_tab(desk_tab, cx);
        s.hand_back_remote_browser_tab(desk_tab, cx);
        s.close_right_pane_tab(RightPaneLens::Browser(desk_tab), cx);

        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::BrowserMcpCommand {
                    call_id: 77,
                    owner: owner.clone(),
                    command: HostBrowserRequest {
                        scope: HostBrowserScope {
                            session_id: "sess-1".into(),
                            tab_id: 0,
                        },
                        command: HostBrowserCommand::OpenTab {
                            url: "https://localhost:3000/".into(),
                        },
                    },
                },
            },
            cx,
        );
    });
    let rec_77 = Arc::clone(&recorded);
    pump_until(
        cx,
        Box::new(move |_| {
            rec_77
                .lock()
                .unwrap()
                .iter()
                .any(|r| matches!(r, HostRequest::BrowserMcpReply { call_id: 77, .. }))
        }),
    );

    let agent_tab_id = state.read_with(cx, |s, _| {
        s.browser_tabs.last().map(|t| t.id).expect("agent tab")
    });
    state.update(cx, |s, cx| {
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::BrowserMcpCommand {
                    call_id: 78,
                    owner,
                    command: HostBrowserRequest {
                        scope: HostBrowserScope {
                            session_id: "sess-1".into(),
                            tab_id: agent_tab_id,
                        },
                        command: HostBrowserCommand::SnapshotPage {},
                    },
                },
            },
            cx,
        );
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::BrowserTabLifecycle {
                    action: BrowserTabLifecycleAction::ClearHighlight {
                        label: format!("browser-{agent_tab_id}"),
                    },
                },
            },
            cx,
        );
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::Resync,
            },
            cx,
        );
    });
    let rec_done = Arc::clone(&recorded);
    let s_done = state.clone();
    pump_until(
        cx,
        Box::new(move |cx| {
            let tab_gone = s_done.read_with(cx, |s, _| {
                s.browser_tabs.iter().all(|t| t.id != agent_tab_id)
            });
            let reqs = rec_done.lock().unwrap();
            tab_gone
                && reqs
                    .iter()
                    .any(|r| matches!(r, HostRequest::SendPrompt { .. }))
                && reqs
                    .iter()
                    .any(|r| matches!(r, HostRequest::ResolvePermission { .. }))
                && reqs.iter().any(|r| {
                    matches!(
                        r,
                        HostRequest::BrowserTabSync {
                            event: BrowserTabSyncEvent::Closed { .. },
                            ..
                        }
                    )
                })
                && reqs
                    .iter()
                    .any(|r| matches!(r, HostRequest::BrowserMcpReply { call_id: 78, .. }))
        }),
    );

    state.read_with(cx, |s, _| {
        assert!(s.browser_tabs.iter().all(|t| t.id != agent_tab_id));
    });
    let reqs = recorded.lock().unwrap();
    assert!(
        reqs.iter()
            .any(|r| matches!(r, HostRequest::SendPrompt { chat_id, .. } if chat_id == "rem-c1"))
    );
    assert!(
        reqs.iter()
            .any(|r| matches!(r, HostRequest::ResolvePermission { .. }))
    );
    assert!(reqs.iter().any(|r| matches!(
        r,
        HostRequest::BrowserTabSync {
            event: BrowserTabSyncEvent::Attach { .. },
            ..
        }
    )));
    assert!(reqs.iter().any(|r| matches!(
        r,
        HostRequest::BrowserTabSync {
            event: BrowserTabSyncEvent::TakeOver { .. },
            ..
        }
    )));
    assert!(reqs.iter().any(|r| matches!(
        r,
        HostRequest::BrowserTabSync {
            event: BrowserTabSyncEvent::HandBack { .. },
            ..
        }
    )));
    assert!(reqs.iter().any(|r| matches!(
        r,
        HostRequest::BrowserTabSync {
            event: BrowserTabSyncEvent::Closed { .. },
            ..
        }
    )));
    assert!(reqs.iter().any(|r| matches!(
        r,
        HostRequest::BrowserMcpReply {
            call_id: 77,
            outcome: Ok(res),
            lease_sync: Some(_),
        } if matches!(res.result, HostBrowserResultData::OpenTab { .. })
    )));
    assert!(reqs.iter().any(|r| matches!(
        r,
        HostRequest::BrowserMcpReply {
            call_id: 78,
            outcome: Err(HostBrowserFailure::Unavailable),
            ..
        }
    )));
}

fn seed_turn(rt: &BackendRuntime, project: &str, chat: &str, binding: &str, state: &str) {
    let conn = rt.engine().database().write_connection().unwrap();
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO agent_sessions(id,project_id,chat_id,ordinal,binding_id,binding_digest,
           external_session_id,capabilities_json,state,residency,legacy,revision,
           projection_revision,created_at,updated_at)
         VALUES('s-{chat}','{project}','{chat}',1,'{binding}',printf('%064d',0),'ext',
           '{PENDING_CAPABILITIES_JSON}','ready','cold',0,1,0,1,1);
         INSERT INTO chat_session_heads(project_id,chat_id,session_id,installed_revision,
           installed_at) VALUES('{project}','{chat}','s-{chat}',0,1);
         INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
           client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
         VALUES('t-{chat}','{project}','{chat}','s-{chat}',1,1,'t-{chat}','{state}',
           'correlated',1,5,5,IIF('{state}' IN ('completed','interrupted','cancelled','failed','deliveryUnknown'),5,NULL));
         PRAGMA foreign_keys=ON;"
    ))
    .unwrap();
}

struct TwoComputers {
    rt: BackendRuntime,
    far: BackendRuntime,
    iid: HostInstanceId,
    project: String,
    far_project: String,
    far_repo: PathBuf,
    chat: String,
    snap: ResyncSnapshot,
    recorded: Arc<Mutex<Vec<HostRequest>>>,
    online: watch::Sender<bool>,
    failing_reads: Arc<AtomicUsize>,
    _guards: [RuntimeGuard; 2],
}

fn two_computers(remote_agents: &[HarnessDefinition]) -> TwoComputers {
    let [dir, far_dir] = ["here", "there"].map(temp_dir);
    let [repo, far_repo] = [dir.join("repo"), far_dir.join("repo")];
    fs::create_dir_all(&repo).unwrap();
    fs::create_dir_all(&far_repo).unwrap();
    let rt = BackendRuntime::open_in(dir.clone()).unwrap();
    let far = BackendRuntime::open_in(far_dir.clone()).unwrap();
    let guards = [(&rt, dir), (&far, far_dir)].map(|(rt, dir)| RuntimeGuard(rt.clone(), dir));
    let project = rt.create_project(&repo).unwrap().project.unwrap().id;
    let far_project = far.create_project(&far_repo).unwrap().project.unwrap().id;
    let chat = far.create_chat(&far_project).unwrap();
    seed_turn(&far, &far_project, &chat, "second-acp", "completed");

    let iid = HostInstanceId::new();
    let rec = sample_record(iid, "Linux box");
    rt.upsert_remote_host(rec).unwrap();
    let recorded = Arc::new(Mutex::new(Vec::new()));
    let snap = ResyncSnapshot {
        bootstrap: far.bootstrap().unwrap(),
        open_requests: Vec::new(),
        visible_pages: Vec::new(),
        harnesses: remote_agents.to_vec(),
        repo_state: None,
        active_browser_tabs: Vec::new(),
        event_log_id: Uuid::new_v4(),
        event_seq: 1,
    };
    let online = watch::Sender::new(true);
    let failing_reads = Arc::<AtomicUsize>::default();
    let computers = TwoComputers {
        rt,
        far,
        iid,
        project,
        far_project,
        far_repo,
        chat,
        snap,
        recorded,
        online,
        failing_reads,
        _guards: guards,
    };
    computers.connect_again();
    computers
}

impl TwoComputers {
    fn connect_again(&self) {
        self.online.send_replace(true);
        let conn = Arc::new(MockRemoteConnector {
            host_id: self.iid,
            recorded: Arc::clone(&self.recorded),
            snap: self.snap.clone(),
            active_tabs: Arc::default(),
            engine: Some(self.far.engine().clone()),
            failing_reads: Arc::clone(&self.failing_reads),
            online: self.online.clone(),
        });
        let record = sample_record(self.iid, "Linux box");
        let connected = self.rt.connect_test_remote_session(record, conn);
        self.rt.tokio_handle().block_on(connected).unwrap();
    }
}

fn let_time_pass(cx: &mut TestAppContext) {
    cx.executor().advance_clock(Duration::from_millis(100));
    std::thread::sleep(Duration::from_millis(2));
    cx.run_until_parked();
}

fn wait_for(
    cx: &mut TestAppContext,
    state: &gpui::Entity<WorkbenchState>,
    what: &str,
    ready: impl Fn(&WorkbenchState) -> bool,
) {
    let give_up = std::time::Instant::now() + Duration::from_secs(60);
    cx.run_until_parked();
    loop {
        if state.read_with(cx, |s, _| ready(s)) {
            break;
        }
        assert!(
            std::time::Instant::now() < give_up,
            "never happened: {what}"
        );
        let_time_pass(cx);
    }
    for _ in 0..40 {
        let_time_pass(cx);
    }
}

#[gpui::test]
fn replies_and_new_threads_keep_the_agents_of_each_computer(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let scripted = || agent("scripted", "scripted-acp");
    let second = || agent("second", "second-acp");
    let here = || vec![scripted(), agent("third", "third-acp")];
    let cases = [
        (vec![second()], true),
        (vec![scripted(), second()], true),
        (vec![scripted()], false),
    ];
    for (remote_agents, sends) in cases {
        for (opened_before, stays_open) in [(false, false), (true, false), (true, true)] {
            let computers = two_computers(&remote_agents);
            let TwoComputers {
                rt, far, iid, snap, ..
            } = &computers;
            let (iid, snap) = (*iid, snap.clone());
            let (far_project, chat) = (computers.far_project.clone(), computers.chat.clone());
            let recorded = &computers.recorded;
            let state = cx.new(|_| WorkbenchState::new(rt.clone()));
            state.update(cx, |s, cx| {
                s.refresh_host_registry();
                s.harnesses = here();
                s.selected_harness_id = Some("scripted".into());
                s.choose_new_thread_project(None, cx);
                s.select_harness_for_chat(NEW_THREAD_KEY, "third".into(), cx);
                s.apply_remote_resync_snapshot(iid, snap, cx);
            });
            wait_for(cx, &state, "its state is known before a new turn", |s| {
                s.thread_of_chat(&chat)
                    .is_some_and(|row| row.rail.is_some())
            });
            if opened_before {
                state.update(cx, |s, cx| s.switch_host(HostId::Remote(iid), cx));
                wait_for(cx, &state, "an agent of the remote is chosen", |s| {
                    let agent = s.selection_for_chat(NEW_THREAD_KEY).harness_id;
                    (remote_agents.iter()).any(|it| Some(&it.id) == agent.as_ref())
                });
                state.update(cx, |s, cx| {
                    assert_eq!(s.new_thread_target_gone(), None);
                    assert_eq!(s.trash_name(), "Trash", "the remote runs Linux");
                    s.choose_new_thread_project(Some(&far_project), cx);
                    s.select_chat(chat.clone(), cx);
                });
                wait_for(cx, &state, "the chat opens", |s| {
                    s.chat_pages.contains_key(&chat)
                });
            }
            if opened_before && !stays_open {
                let started_there = far.create_chat(&far_project).unwrap();
                seed_turn(far, &far_project, &started_there, "second-acp", "running");
                state.update(cx, |s, cx| s.switch_host(HostId::Local, cx));
                wait_for(cx, &state, "the new thread is listed as running", |s| {
                    let row = s.thread_of_chat(&started_there);
                    row.is_some_and(|row| s.listed_thread_status(row) == Some(Status::Running))
                });
                state.read_with(cx, |s, _| {
                    assert!(s.new_thread_project().is_none(), "no project was chosen");
                    let agent = s.selection_for_chat(NEW_THREAD_KEY).harness_id;
                    assert_eq!(agent.as_deref(), Some("third"));
                });
            }
            state.update(cx, |s, cx| {
                if !stays_open {
                    s.harnesses = here();
                }
                s.selected_harness_id = Some("scripted".into());
                s.reply_to_thread(&far_project, &chat, "Go on".into(), cx);
            });
            let sent = || -> Vec<_> {
                (recorded.lock().unwrap().iter())
                    .filter_map(|request| match request {
                        HostRequest::SendPrompt {
                            chat_id,
                            binding_id,
                            ..
                        } => Some((chat_id.clone(), binding_id.clone())),
                        _ => None,
                    })
                    .collect()
            };
            wait_for(cx, &state, "the reply is sent or kept", |s| {
                !sent().is_empty() || s.restored_drafts.contains_key(&chat)
            });
            let sent = sent();
            let kept = state.read_with(cx, |s, _| s.restored_drafts.get(&chat).cloned());
            if sends {
                assert_eq!(sent, [(chat.clone(), "second-acp".into())]);
                assert_eq!(kept, None);
            } else {
                assert!(sent.is_empty(), "never another agent: {sent:?}");
                assert_eq!(kept.as_deref(), Some("Go on"));
            }
        }
    }
}

#[gpui::test]
fn a_chat_opened_before_the_sign_in_stays_open_after_it(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let computers = two_computers(&[]);
    let (rt, far, iid) = (&computers.rt, &computers.far, computers.iid);
    let other_repo = computers.far_repo.with_file_name("used-last");
    fs::create_dir_all(&other_repo).unwrap();
    let used_last = far.create_project(&other_repo).unwrap().project.unwrap().id;
    far.create_chat(&used_last).unwrap();
    let mut events = rt.subscribe_runtime_events();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let mut wait =
        |cx: &mut TestAppContext, what: &str, is_so: &dyn Fn(&WorkbenchState) -> bool| {
            let started = std::time::Instant::now();
            while !state.read_with(cx, |s, _| is_so(s)) {
                assert!(started.elapsed() < Duration::from_secs(60), "never: {what}");
                while let Ok(event) = events.try_recv() {
                    state.update(cx, |s, cx| s.handle_runtime_events(vec![event], cx));
                }
                let_time_pass(cx);
            }
        };
    let last_there = || {
        let asked = far
            .engine()
            .dispatch("this-computer", HostRequest::Bootstrap);
        let Ok(HostResponse::Bootstrap(seen)) = far.tokio_handle().block_on(asked) else {
            panic!("expected a bootstrap");
        };
        seen.project.unwrap().id
    };
    let is_loaded = |s: &WorkbenchState, chat: &str| {
        s.active_chat_id.as_deref() == Some(chat) && s.chat_pages.contains_key(chat)
    };

    computers.online.send_replace(false);
    wait(cx, "the connection is cut", &|_| {
        !rt.is_remote_host_connected(iid)
    });
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(iid, &computers.snap.bootstrap);
        s.switch_host(HostId::Remote(iid), cx);
        s.select_chat_in_project(&computers.far_project, computers.chat.clone(), cx);
    });
    wait(cx, "the chat can't load", &|s| {
        s.chat_load_errors.contains_key(&computers.chat)
    });
    assert_eq!(last_there(), used_last);

    computers.online.send_replace(true);
    wait(cx, "the host goes to the project of the chat", &|_| {
        last_there() == computers.far_project
    });
    wait(cx, "the chat loads", &|s| is_loaded(s, &computers.chat));

    state.update(cx, |s, cx| s.create_private_chat(cx));
    wait(cx, "a new chat without a project loads", &|s| {
        let chat = s.active_chat_id.clone().unwrap_or_default();
        chat != computers.chat && is_loaded(s, &chat)
    });
    state.read_with(cx, |s, _| {
        assert_eq!(s.active_project.as_ref().unwrap().id, last_there());
        assert!(s.is_active_project_private());
    });
}

fn seed_edit_and_24_later_turns(rt: &BackendRuntime, project: &str, chat: &str) {
    seed_turn(rt, project, chat, "second-acp", "completed");
    let root = &rt.bootstrap().unwrap().project.unwrap().roots[0].id;
    let edit = format!(
        r#"{{"kind":"fileChangeDiff","payload":{{"resource":{{"kind":"resource","resource":{{"rootId":"{root}","relativePath":"early.rs"}}}},"summary":"Updated","additions":1,"deletions":0,"operation":"updated","truncated":false}}}}"#
    );
    let digest = sage_acp_store::hex_digest(edit.as_bytes());
    let conn = rt.engine().database().write_connection().unwrap();
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,origin,
           kind,lifecycle,payload_json,payload_bytes,payload_digest,created_at,updated_at,terminal_at)
         VALUES('i-{chat}','{project}','{chat}','s-{chat}','t-{chat}',1,1,'primary',
           'fileChangeDiff','completed','{edit}',{},'{digest}',1,1,1);
         WITH RECURSIVE later(n) AS (SELECT 2 UNION ALL SELECT n+1 FROM later WHERE n<25)
         INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
           client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
         SELECT 't-{chat}-'||n,'{project}','{chat}','s-{chat}',1,n,'t-{chat}-'||n,'completed',
           'correlated',1,5,5,5 FROM later;
         PRAGMA foreign_keys=ON;",
        edit.len()
    ))
    .unwrap();
}

#[gpui::test]
fn a_long_chat_keeps_its_early_edits_when_the_computer_changes(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let computers = two_computers(&[]);
    let (rt, far, iid) = (&computers.rt, &computers.far, computers.iid);
    let [here, there] =
        [(rt, &computers.project), (far, &computers.far_project)].map(|(rt, project)| {
            let chat = rt.create_chat(project).unwrap();
            seed_edit_and_24_later_turns(rt, project, &chat);
            chat
        });
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let is_counted = |chat: &str| {
        let chat = chat.to_owned();
        move |s: &WorkbenchState| {
            s.active_chat_id.as_ref() == Some(&chat) && s.active_chat_edited_files(false).len() == 1
        }
    };
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.reload_bootstrap();
        s.select_chat(here.clone(), cx);
        s.reload_visible_chats(cx);
    });
    wait_for(cx, &state, "opened here", is_counted(&here));

    let resync = HostRequest::ResyncSnapshot {
        active_project_id: Some(computers.far_project.clone()),
        visible_chat_ids: vec![there.clone()],
    };
    let resync = far.engine().dispatch("this-computer", resync);
    let Ok(HostResponse::ResyncSnapshot(snap)) = rt.tokio_handle().block_on(resync) else {
        panic!("the remote lists its chats");
    };
    state.update(cx, |s, cx| {
        s.switch_host(HostId::Remote(iid), cx);
        s.apply_remote_resync_snapshot(iid, *snap, cx);
    });
    wait_for(cx, &state, "opened there", is_counted(&there));

    state.update(cx, |s, cx| {
        s.switch_host(HostId::Local, cx);
    });
    wait_for(cx, &state, "back here", is_counted(&here));
}

#[gpui::test]
fn threads_of_this_computer_keep_their_state_beside_a_remote_one(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let computers = two_computers(&[]);
    let (rt, iid) = (&computers.rt, computers.iid);
    let states = ["completed", "waitingUser", "running"];
    let chats = states.map(|state| {
        let chat = rt.create_chat(&computers.project).unwrap();
        seed_turn(rt, &computers.project, &chat, "second-acp", state);
        chat
    });
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let shown = |s: &WorkbenchState| {
        let row = |chat: &String| s.listed_thread_status(s.thread_of_chat(chat)?);
        chats.each_ref().map(row)
    };
    let known = [Status::Review, Status::NeedsInput, Status::Running].map(Some);
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.apply_remote_resync_snapshot(iid, computers.snap.clone(), cx);
    });
    wait_for(cx, &state, "the states are read", |s| shown(s) == known);

    state.update(cx, |s, cx| {
        s.switch_host(HostId::Remote(iid), cx);
        assert_eq!(shown(s), known, "no state is lost on the way");
    });
    for _ in 0..40 {
        let_time_pass(cx);
        assert_eq!(state.read_with(cx, |s, _| shown(s)), known);
    }
    let conn = rt.engine().database().write_connection().unwrap();
    conn.execute(
        "UPDATE turns SET state='completed',terminal_at=9,updated_at=9 WHERE chat_id=?1",
        [&chats[2]],
    )
    .unwrap();
    drop(conn);
    computers.online.send_replace(false);
    state.update(cx, |s, cx| {
        let event = HostEvent::ProjectionChanged {
            project_id: computers.project.clone(),
            chat_id: chats[2].clone(),
        };
        let host_id = HostId::Local;
        s.handle_host_event_envelope(HostEventEnvelope { host_id, event }, cx);
    });
    let known = [Status::Review, Status::NeedsInput, Status::Review].map(Some);
    wait_for(cx, &state, "a turn here ends", |s| shown(s) == known);
    assert_eq!(state.read_with(cx, |s, _| shown(s)), known);

    computers.online.send_replace(true);
    let title = |s: &WorkbenchState| Some(s.thread_of_chat(&chats[0])?.thread.title.clone());
    state.update(cx, |s, cx| {
        s.rename_thread(&computers.project, &chats[0], "Renamed here", cx);
    });
    for _ in 0..40 {
        let_time_pass(cx);
    }
    state.update(cx, |s, cx| {
        s.ensure_thread_list(cx);
    });
    wait_for(cx, &state, "the new name shows", |s| {
        title(s).as_deref() == Some("Chat: Renamed here")
    });
    state.update(cx, |s, cx| {
        rt.archive_chat_for_host(HostId::Local, &computers.project, &chats[2])
            .unwrap();
        s.retry_bootstrap_for_active_host(cx);
        s.ensure_thread_list(cx);
    });
    wait_for(cx, &state, "the archived thread goes", |s| {
        s.thread_of_chat(&chats[2]).is_none()
    });
}

#[gpui::test]
fn a_cut_connection_shows_at_once_and_in_plain_words(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let computers = two_computers(&[]);
    let (rt, iid, chat) = (&computers.rt, computers.iid, &computers.chat);
    let mut events = rt.subscribe_runtime_events();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let (_view, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    state.update(vcx, |s, cx| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(iid, &computers.snap.bootstrap);
        s.set_window_mode(WorkbenchWindowMode::Surface, cx);
        s.open_surface_page(SurfacePage::Threads, cx);
    });
    for _ in 0..20 {
        let_time_pass(vcx);
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }
    let at = vcx.debug_bounds("threads-as-board").unwrap().center();
    vcx.simulate_click(at, Modifiers::default());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    assert!(vcx.debug_bounds("lane-Not loaded").is_none());

    computers.online.send_replace(false);
    let cut = std::time::Instant::now();
    while vcx.debug_bounds("lane-Not loaded").is_none() {
        assert!(cut.elapsed() < Duration::from_secs(60), "never shown");
        while let Ok(event) = events.try_recv() {
            state.update(vcx, |s, cx| s.handle_runtime_events(vec![event], cx));
        }
        let_time_pass(vcx);
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    }

    let plain = "The remote host is not connected. Connect it, then try again.";
    state.update(vcx, |s, cx| {
        s.ensure_threads([(computers.far_project.as_str(), chat.as_str())], cx);
    });
    wait_for(vcx, &state, "the peek has its answer", |s| {
        s.thread_load_error(chat).is_some()
    });
    state.update(vcx, |s, cx| {
        assert_eq!(s.thread_load_error(chat), Some(plain));
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.switch_host(HostId::Remote(iid), cx);
        s.select_chat_in_project(&computers.far_project, chat.clone(), cx);
    });
    wait_for(vcx, &state, "the chat has its answer", |s| {
        s.chat_load_errors.contains_key(chat)
    });
    let shown = state.read_with(vcx, |s, _| s.chat_load_errors[chat].clone());
    assert_eq!(shown, plain);
    wait_for(vcx, &state, "the workspace can't load", |s| {
        s.bootstrap_error.is_some()
    });

    computers.online.send_replace(true);
    let again = std::time::Instant::now();
    let is_whole = |s: &WorkbenchState| {
        s.chat_pages.contains_key(chat) && s.bootstrap_error.is_none() && !s.projects.is_empty()
    };
    while !state.read_with(vcx, |s, _| is_whole(s)) {
        assert!(again.elapsed() < Duration::from_secs(60), "never loaded");
        while let Ok(event) = events.try_recv() {
            state.update(vcx, |s, cx| s.handle_runtime_events(vec![event], cx));
        }
        let_time_pass(vcx);
    }
}

#[gpui::test]
fn a_conflict_on_a_remote_computer_is_resolved_and_aborted_there(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let computers = two_computers(&[]);
    let repo = &computers.far_repo;
    let git = |args: &str| {
        let identity = ["-c", "user.name=Sage", "-c", "user.email=sage@example.com"];
        let mut git = std::process::Command::new("git");
        git.args(identity).args(args.split(' ')).current_dir(repo);
        git.output().unwrap().status.success()
    };
    let write = |text: &str| fs::write(repo.join("a.txt"), text).unwrap();
    write("one\n");
    assert!(
        git("init -q -b main")
            && git("config core.autocrlf false")
            && git("add a.txt")
            && git("commit -qm one")
    );
    write("theirs\n");
    assert!(git("checkout -qb other") && git("commit -qam theirs"));
    assert!(git("checkout -q main"));
    write("ours\n");
    assert!(git("commit -qam ours") && !git("merge -q other"));

    let state = cx.new(|_| WorkbenchState::new(computers.rt.clone()));
    let (_view, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    state.update(vcx, |s, cx| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(computers.iid, &computers.snap.bootstrap);
        s.switch_host(HostId::Remote(computers.iid), cx);
    });
    let_time_pass(vcx);
    let mut events = computers.rt.subscribe_runtime_events();
    let there = computers.far.engine().repo_state();
    let far_project = &computers.far_project;
    let _ = (computers.far.tokio_handle())
        .block_on(there.refresh_and_wait(far_project, RefreshReason::UserRefresh));
    state.update(vcx, |s, cx| {
        let event = HostEvent::RepoStateChanged {
            project_id: Some(far_project.clone()),
        };
        let host_id = HostId::Remote(computers.iid);
        s.handle_host_event_envelope(HostEventEnvelope { host_id, event }, cx);
    });
    let listed = std::time::Instant::now();
    let is_conflicted = |s: &WorkbenchState| {
        let mut changes = s.repositories.roots.iter().flat_map(|root| &root.changes);
        changes.any(|change| change.index_status == "conflicted")
    };
    while !state.read_with(vcx, |s, _| is_conflicted(s)) {
        assert!(listed.elapsed() < Duration::from_secs(60), "never listed");
        while let Ok(event) = events.try_recv() {
            state.update(vcx, |s, cx| s.handle_runtime_events(vec![event], cx));
        }
        let_time_pass(vcx);
    }
    state.update(vcx, |s, cx| {
        s.editor_rail_tab = EditorRailTab::Git;
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
    });
    let_time_pass(vcx);
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let root = state.read_with(vcx, |s, _| s.repositories.roots[0].root_id.clone());
    let row = &*format!("scm-conflicts-{root}:a.txt").leak();
    let over = vcx.debug_bounds(row).unwrap().center();
    vcx.simulate_mouse_move(over, None, Modifiers::default());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    write("settled\n");
    let resolved = vcx.debug_bounds(format!("{row}-resolved").leak()).unwrap();
    vcx.simulate_click(resolved.center(), Modifiers::default());
    let far_says = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .output();
        String::from_utf8(out.unwrap().stdout).unwrap()
    };
    let wait_there = |vcx: &mut gpui::VisualTestContext, what: &str, done: &dyn Fn() -> bool| {
        let asked = std::time::Instant::now();
        while !done() {
            assert!(asked.elapsed() < Duration::from_secs(60), "never {what}");
            let_time_pass(vcx);
        }
        for _ in 0..40 {
            let_time_pass(vcx);
        }
        vcx.update(|w, cx| w.draw(cx).clear(cx));
    };
    wait_there(vcx, "resolved", &|| {
        far_says(&["ls-files", "-u"]).is_empty()
    });
    let abort = vcx.debug_bounds("scm-abort").unwrap();
    vcx.simulate_click(abort.center(), Modifiers::default());
    vcx.update(|w, cx| w.draw(cx).clear(cx));
    let sure = vcx.debug_bounds("scm-question-ok").unwrap();
    vcx.simulate_click(sure.center(), Modifiers::default());
    let has_merge = || repo.join(".git/MERGE_HEAD").exists();
    wait_there(vcx, "aborted", &|| !has_merge());
    assert_eq!(fs::read_to_string(repo.join("a.txt")).unwrap(), "ours\n");
}

#[gpui::test]
fn a_new_result_of_a_remote_thread_stays_new_until_it_is_opened(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let computers = two_computers(&[]);
    let (iid, chat) = (computers.iid, &computers.chat);
    let mut events = computers.rt.subscribe_runtime_events();
    let state = cx.new(|_| WorkbenchState::new(computers.rt.clone()));
    let is_new = |s: &WorkbenchState| s.thread_of_chat(chat).map(|row| row.unread);
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(iid, &computers.snap.bootstrap);
        s.switch_host(HostId::Remote(iid), cx);
    });
    wait_for(cx, &state, "the result is new", |s| is_new(s) == Some(true));
    let other = computers.far.create_chat(&computers.far_project).unwrap();
    seed_turn(
        &computers.far,
        &computers.far_project,
        &other,
        "second-acp",
        "completed",
    );

    let mut cut_or_connect = |cx: &mut TestAppContext, online: bool| {
        computers.online.send_replace(online);
        let is_there =
            |s: &WorkbenchState, _: &gpui::App| s.is_host_connected(&HostId::Remote(iid));
        let give_up = std::time::Instant::now() + Duration::from_secs(60);
        let mut settling = 0..40;
        while state.read_with(cx, is_there) != online || settling.next().is_some() {
            assert!(std::time::Instant::now() < give_up, "online: {online}");
            while let Ok(event) = events.try_recv() {
                state.update(cx, |s, cx| s.handle_runtime_events(vec![event], cx));
            }
            let_time_pass(cx);
        }
        state.read_with(cx, |s, _| is_new(s))
    };
    assert_eq!(cut_or_connect(cx, false), Some(true));
    assert_eq!(cut_or_connect(cx, true), Some(true));
    let other_is_new = |s: &WorkbenchState| s.thread_of_chat(&other).map(|row| row.unread);
    wait_for(cx, &state, "the other result is new", |s| {
        other_is_new(s) == Some(true)
    });
    cut_or_connect(cx, false);
    state.update(cx, |s, cx| {
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.select_chat(other.clone(), cx);
    });
    wait_for(cx, &state, "the other chat can't load", |s| {
        s.chat_load_errors.contains_key(&other)
    });
    assert_eq!(state.read_with(cx, |s, _| other_is_new(s)), Some(true));
    cut_or_connect(cx, true);
    wait_for(cx, &state, "the other result is seen", |s| {
        other_is_new(s) == Some(false)
    });
    state.update(cx, |s, cx| {
        s.select_chat(chat.clone(), cx);
        s.ensure_thread_list(cx);
    });
    wait_for(cx, &state, "the result is seen", |s| {
        is_new(s) == Some(false)
    });
    state.update(cx, |s, cx| s.switch_host(HostId::Local, cx));
    wait_for(cx, &state, "the result stays seen", |s| {
        is_new(s) == Some(false)
    });
    state.update(cx, |s, cx| s.mark_chat_unread(chat, cx));
    assert_eq!(state.read_with(cx, |s, _| is_new(s)), Some(true));
    state.update(cx, |s, cx| {
        s.switch_host(HostId::Remote(iid), cx);
        s.select_chat(chat.clone(), cx);
    });
    wait_for(cx, &state, "the result is seen", |s| {
        is_new(s) == Some(false)
    });
    assert_eq!(cut_or_connect(cx, false), Some(false));
}

#[gpui::test]
fn a_thread_that_two_computers_hold_keeps_the_state_of_each(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let computers = two_computers(&[]);
    let (rt, iid, chat) = (&computers.rt, computers.iid, &computers.chat);
    let here = rt.create_chat(&computers.project).unwrap();
    let conn = rt.engine().database().write_connection().unwrap();
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys=OFF; UPDATE chats SET id='{chat}' WHERE id='{here}';
         UPDATE chat_tabs SET chat_id='{chat}' WHERE chat_id='{here}';"
    ))
    .unwrap();
    drop(conn);
    seed_turn(rt, &computers.project, chat, "second-acp", "running");
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(iid, &computers.snap.bootstrap);
        s.switch_host(HostId::Remote(iid), cx);
    });
    let shown = |s: &WorkbenchState| {
        let status = |host_id| {
            let mut rows = s.thread_list().rows().iter();
            let row = rows.find(|row| row.host_id == host_id && row.thread.thread_id == *chat)?;
            s.listed_thread_status(row)
        };
        [HostId::Local, HostId::Remote(iid)].map(status)
    };
    let own = [Status::Running, Status::Review].map(Some);
    wait_for(cx, &state, "both are read", |s| {
        shown(s).iter().all(Option::is_some)
    });
    assert_eq!(state.read_with(cx, |s, _| shown(s)), own);
}

#[gpui::test]
fn a_failed_read_of_remote_threads_is_tried_again(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    for chosen in [true, false] {
        let computers = two_computers(&[]);
        let (iid, chat) = (computers.iid, &computers.chat);
        computers.failing_reads.store(3, Relaxed);
        let state = cx.new(|_| WorkbenchState::new(computers.rt.clone()));
        state.update(cx, |s, cx| {
            s.refresh_host_registry();
            if chosen {
                s.switch_host(HostId::Remote(iid), cx);
            }
            s.apply_remote_resync_snapshot(iid, computers.snap.clone(), cx);
        });
        wait_for(cx, &state, "the state is read in the end", |s| {
            let row = s.thread_of_chat(chat);
            row.and_then(|row| s.listed_thread_status(row)) == Some(Status::Review)
        });
        assert_eq!(computers.failing_reads.load(Relaxed), 0);
    }
}

#[gpui::test]
fn remote_threads_are_listed_as_cached_when_sage_starts_without_the_connection(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    let computers = two_computers(&[]);
    let (rt, iid, chat) = (&computers.rt, computers.iid, &computers.chat);
    let before = cx.new(|_| WorkbenchState::new(rt.clone()));
    before.update(cx, |s, _| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(iid, &computers.snap.bootstrap);
    });
    computers.online.send_replace(false);
    let settings = rt.settings();
    let saved = std::time::Instant::now();
    while settings
        .remote_host_threads(&iid.to_string())
        .unwrap()
        .is_empty()
    {
        assert!(saved.elapsed() < Duration::from_secs(60), "never kept");
        let_time_pass(cx);
    }
    wait_for(cx, &before, "the connection is cut", |_| {
        !rt.is_remote_host_connected(iid)
    });

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| s.ensure_thread_list(cx));
    wait_for(cx, &state, "the thread is listed as cached", |s| {
        s.thread_of_chat(chat)
            .is_some_and(|row| s.is_row_offline_cached(row))
    });
    cx.update(gpui_component::init);
    let (_view, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    let row: &'static str = format!("now-row-{chat}").leak();
    for chosen in [HostId::Local, HostId::Remote(iid)] {
        state.update(vcx, |s, cx| {
            s.complete_onboarding(cx);
            s.set_window_mode(WorkbenchWindowMode::Surface, cx);
            s.open_surface_page(SurfacePage::Now, cx);
            s.switch_host(chosen, cx);
        });
        wait_for(vcx, &state, "the start is over", |s| s.bootstrap_loaded);
        vcx.update(|w, cx| w.draw(cx).clear(cx));
        let has_error = state.read_with(vcx, |s, _| s.bootstrap_error.is_some());
        assert_eq!(has_error, chosen.is_remote());
        assert!(vcx.debug_bounds(row).is_some(), "Now on {chosen:?}");
    }
}

#[gpui::test]
fn a_password_goes_to_the_computer_that_asks_and_never_into_a_chat(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    cx.update(register_keybindings);
    let computers = two_computers(&[]);
    let (rt, chat) = (&computers.rt, computers.rt.create_chat(&computers.project));
    let mut events = rt.subscribe_runtime_events();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let (view, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    state.update(vcx, |s, cx| {
        s.complete_onboarding(cx);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.select_chat_in_project(&computers.project, chat.unwrap(), cx);
    });
    let accepted = (true, "enter", Some("open sesame"));
    let cancelled = (true, "escape", None);
    let still_typing = (false, "enter escape", None);
    for (clicks, keys, sent) in [accepted, accepted, cancelled, accepted, still_typing] {
        vcx.simulate_keystrokes("a backspace");
        let corner = gpui::point(px(2.0), px(2.0));
        vcx.simulate_mouse_move(corner, None, Modifiers::default());
        if clicks {
            vcx.simulate_click(corner, Modifiers::default());
        }
        let runtime = rt.clone();
        let answer = rt.tokio_handle().spawn(async move {
            let words = "Password for me@linux-box:".into();
            runtime.ask_to_sign_in("Linux box".into(), words).await
        });
        let mut hear = |vcx: &mut gpui::VisualTestContext, asks: bool| {
            wait_for(vcx, &state, "the question changes", |_| {
                rt.sign_in_question().is_some() == asks
            });
            while let Ok(event) = events.try_recv() {
                state.update(vcx, |s, cx| s.handle_runtime_events(vec![event], cx));
            }
            vcx.run_until_parked();
        };
        hear(vcx, true);
        vcx.simulate_input("open sesame");
        vcx.simulate_keystrokes(keys);
        hear(vcx, false);
        let answer = rt.tokio_handle().block_on(answer).unwrap();
        assert_eq!(answer.as_ref().map(|typed| typed.as_str()), sent);
        assert!(vcx.debug_bounds("sign-in-dialog").is_none());
        let typed = view.read_with(vcx, |view, cx| view.composer_snapshot(false, cx).1);
        assert_eq!(typed, "", "the password is not in the chat");
    }
}

#[cfg(unix)]
fn pretend_agent(
    far: &BackendRuntime,
    dir: &std::path::Path,
    id: &str,
    version: &str,
    login: &str,
) {
    use std::os::unix::fs::PermissionsExt as _;
    let program = dir.join(id);
    let script = format!(
        "#!/bin/sh\ncase \"$1\" in\n--version) echo {version};;\nlogin) {login};;\n*) exit 1;;\nesac\n"
    );
    fs::write(&program, script).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let path = program.canonicalize().unwrap().display().to_string();
    (far.engine().save_harness_override(id, Some(&path), None)).unwrap();
    let give_up = std::time::Instant::now() + Duration::from_secs(30);
    let is_found = || {
        let harnesses = far.engine().harness_definitions();
        let mut found = harnesses.iter().filter(|harness| harness.id == id);
        found.any(|harness| harness.resolved_path.as_ref() == Some(&path))
    };
    while !is_found() {
        assert!(std::time::Instant::now() < give_up, "{id} is found");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(unix)]
#[gpui::test]
fn an_agent_there_is_signed_in_with_the_browser_here(cx: &mut TestAppContext) {
    use sage_gpui_core::state::AgentSignInStep;
    const LINK: &str = "https://accounts.google.com/o/oauth2/auth?state=1";
    const DEVICE_LINK: &str = "https://auth.openai.com/codex/device";
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    cx.update(register_keybindings);
    let agents = ["antigravity", "codex"].map(|id| agent(id, id));
    let computers = two_computers(&agents);
    let (far, dir) = (&computers.far, &computers.far_repo);
    let asks_for_code = format!(
        "echo 'Open this URL:'; echo '  {LINK}\"'; echo 'Paste the code:'; read -r code; \
         [ \"$code\" = 4/right ] || {{ echo 'Error: token exchange failed' >&2; exit 1; }}"
    );
    pretend_agent(far, dir, "antigravity", "1.6.2", &asks_for_code);
    let shows_code = format!(
        "printf '1. Open\\n   \\033[94m{DEVICE_LINK}\\033[0m\\n2. Enter\\n   \\033[94mABCD-12345\\033[0m\\n'; \
         while [ ! -e \"$0.done\" ]; do sleep 0.05; done"
    );
    pretend_agent(far, dir, "codex", "codex-cli 0.180.0", &shows_code);

    let state = cx.new(|_| WorkbenchState::new(computers.rt.clone()));
    let (_view, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    state.update(vcx, |s, cx| {
        s.complete_onboarding(cx);
        s.refresh_host_registry();
        s.switch_host(HostId::Remote(computers.iid), cx);
        s.apply_remote_resync_snapshot(computers.iid, computers.snap.clone(), cx);
    });
    let is_waiting = |s: &WorkbenchState| {
        let sign_in = s.hosts.agent_sign_in.as_ref();
        sign_in.is_some_and(|sign_in| matches!(sign_in.step, AgentSignInStep::Waiting { .. }))
    };
    let start = |vcx: &mut gpui::VisualTestContext, id: &str| {
        state.update(vcx, |s, cx| s.sign_in_to_harness(id.into(), cx));
        wait_for(vcx, &state, "the link is there", is_waiting);
        vcx.run_until_parked();
    };

    start(vcx, "antigravity");
    assert_eq!(vcx.opened_url(), Some(format!("{LINK}%22")), "no raw quote");
    vcx.simulate_input("4/wrong");
    vcx.simulate_keystrokes("enter");
    wait_for(vcx, &state, "the refusal is told", |s| {
        let sign_in = s.hosts.agent_sign_in.as_ref();
        sign_in.is_some_and(|sign_in| {
            matches!(&sign_in.step, AgentSignInStep::Failed(why) if why.contains("did not accept the code"))
        })
    });
    state.update(vcx, |s, cx| s.try_agent_sign_in_again(cx));
    wait_for(vcx, &state, "there is a new link", is_waiting);
    vcx.run_until_parked();
    vcx.simulate_input("4/right");
    vcx.simulate_keystrokes("enter");
    let is_closed = |s: &WorkbenchState| s.hosts.agent_sign_in.is_none();
    wait_for(vcx, &state, "the window closes", is_closed);
    let sent = format!("{:?}", computers.recorded.lock().unwrap());
    assert!(sent.contains("FinishHarnessLogin") && !sent.contains("4/right"));

    start(vcx, "codex");
    assert!(vcx.debug_bounds("agent-sign-in-code").is_some());
    vcx.simulate_keystrokes("escape");
    wait_for(vcx, &state, "Escape closes it", is_closed);
    start(vcx, "codex");
    vcx.simulate_keystrokes("enter");
    assert_eq!(vcx.opened_url().as_deref(), Some(DEVICE_LINK));
    let copied = vcx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("ABCD-12345"));
    fs::write(dir.join("codex.done"), "").unwrap();
    wait_for(vcx, &state, "it closes by itself", is_closed);
}

#[gpui::test]
fn stopping_a_host_in_use_asks_first(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let computers = two_computers(&[]);
    let host = HostId::Remote(computers.iid);
    let state = cx.new(|_| WorkbenchState::new(computers.rt.clone()));
    let (view, vcx) = cx.add_window_view(|window, cx| SettingsView::new(state.clone(), window, cx));
    view.update(vcx, |view, cx| {
        view.select_section_for_test(SettingsSection::RemoteHosts, cx);
    });
    vcx.run_until_parked();
    let click = |vcx: &mut VisualTestContext, selector: &'static str| {
        let button = vcx.debug_bounds(selector).expect(selector);
        vcx.simulate_click(button.center(), gpui::Modifiers::none());
    };
    click(vcx, "remote-host-stop-0");
    let give_up = std::time::Instant::now() + Duration::from_secs(30);
    while vcx.debug_bounds("remote-host-stop-anyway-0-ok").is_none() {
        assert!(std::time::Instant::now() < give_up);
        let_time_pass(vcx);
    }
    assert!(state.read_with(vcx, |s, _| s.is_host_connected(&host)));
    click(vcx, "remote-host-stop-anyway-0-ok");
    let is_stopped = |s: &WorkbenchState| !s.is_host_connected(&host);
    wait_for(vcx, &state, "Sage there stops", is_stopped);
}

struct FailsLater(MockRemoteConnector, AtomicUsize, fn() -> TransportError);

impl TransportConnector for FailsLater {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        if self.1.fetch_add(1, Relaxed) == 0 {
            return self.0.connect();
        }
        Box::pin(std::future::ready(Err((self.2)())))
    }
}

fn after_the_next_try_fails(
    error: fn() -> TransportError,
    is_shown: fn(&HostConnectionState) -> bool,
) -> (TwoComputers, String) {
    let computers = two_computers(&[]);
    let (rt, iid) = (&computers.rt, computers.iid);
    let connector = MockRemoteConnector {
        host_id: iid,
        recorded: Arc::default(),
        snap: computers.snap.clone(),
        active_tabs: Arc::default(),
        engine: None,
        failing_reads: Arc::default(),
        online: computers.online.clone(),
    };
    let connector = Arc::new(FailsLater(connector, AtomicUsize::new(0), error));
    let saved = sample_record(iid, "Linux box");
    let id = saved.host_id.clone();
    rt.tokio_handle()
        .block_on(rt.connect_test_remote_session(saved, connector))
        .unwrap();
    computers.online.send_replace(false);
    let give_up = std::time::Instant::now() + Duration::from_secs(30);
    while !is_shown(&rt.host_connection_state(&id)) {
        assert!(std::time::Instant::now() < give_up);
        std::thread::sleep(Duration::from_millis(5));
    }
    (computers, id)
}

#[test]
fn a_new_try_replaces_the_failure_of_the_connection_before() {
    let (computers, id) = after_the_next_try_fails(
        || HostConnectError::SignInCancelled.into(),
        |state| matches!(state, HostConnectionState::Failed { .. }),
    );
    computers.rt.mark_host_connecting(&id);
    assert!(computers.rt.host_connection_state(&id).is_connecting());
}

#[gpui::test]
fn what_you_do_in_a_chat_connects_its_computer_at_once(cx: &mut TestAppContext) {
    let pause = |state: &HostConnectionState| match state {
        HostConnectionState::Reconnecting { next_retry_ms, .. } => *next_retry_ms,
        _ => 0,
    };
    let (computers, id) = after_the_next_try_fails(
        || TransportError::Closed,
        |state| matches!(state, HostConnectionState::Reconnecting { next_retry_ms, .. } if *next_retry_ms > 0),
    );
    let (rt, host_id) = (&computers.rt, HostId::Remote(computers.iid));
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let target = PermissionTarget {
        owner: sage_acp_protocol::scheduler::RuntimeOwner {
            project_id: SageProjectId::parse(&computers.far_project).unwrap(),
            chat_id: SageChatId::parse(&computers.chat).unwrap(),
            session_id: SageAgentSessionId::parse("sess-1").unwrap(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
        },
        turn_id: SageTurnId::parse("turn-1").unwrap(),
        request_id: SageServerRequestId::parse("req-cut").unwrap(),
        accepts_deny_reason: false,
        is_plan_approval: false,
        left_open: None,
    };
    for is_answer in [true, false] {
        let before = pause(&rt.host_connection_state(&id));
        state.update(cx, |s, cx| {
            if is_answer {
                s.answer_request_on_host(host_id, &target, PermissionDecision::AllowOnce, None, cx);
            } else {
                s.cancel_active_send_or_turn(&computers.chat, cx);
            }
        });
        let done = std::time::Instant::now();
        while pause(&rt.host_connection_state(&id)) <= before {
            assert!(done.elapsed() < Duration::from_secs(1), "it only waits");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[gpui::test]
fn retry_in_a_chat_connects_its_computer(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let computers = two_computers(&[]);
    let (rt, iid, chat) = (&computers.rt, computers.iid, &computers.chat);
    rt.disconnect_remote_host(&iid.to_string()).unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let (_view, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    state.update(vcx, |s, cx| {
        s.complete_onboarding(cx);
        s.set_window_mode(WorkbenchWindowMode::Agent, cx);
        s.cache_remote_bootstrap(iid, &computers.snap.bootstrap);
        s.switch_host(HostId::Remote(iid), cx);
        s.select_chat_in_project(&computers.far_project, chat.clone(), cx);
    });
    wait_for(vcx, &state, "the chat can't load", |s| {
        s.chat_load_errors.contains_key(chat)
    });
    rt.disconnect_remote_host(&iid.to_string()).unwrap();
    vcx.update(|window, cx| window.draw(cx).clear(cx));
    let is_left_alone =
        || rt.host_connection_state(&iid.to_string()) == HostConnectionState::Disconnected;
    assert!(is_left_alone());
    let retry = vcx.debug_bounds("chat-err-retry").unwrap().center();
    vcx.simulate_click(retry, Modifiers::default());
    assert!(!is_left_alone());
}

#[gpui::test]
fn a_new_running_thread_there_stays_listed_when_the_connection_is_cut(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let computers = two_computers(&[]);
    let (rt, far, iid) = (&computers.rt, &computers.far, computers.iid);
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.switch_host(HostId::Remote(iid), cx);
    });
    wait_for(cx, &state, "the threads there are listed", |s| {
        s.thread_of_chat(&computers.chat).is_some()
    });
    let chat = far.create_chat(&computers.far_project).unwrap();
    seed_turn(far, &computers.far_project, &chat, "second-acp", "running");
    let status = |s: &WorkbenchState| s.listed_thread_status(s.thread_of_chat(&chat)?);
    let chat_changes = |cx: &mut TestAppContext| {
        state.update(cx, |s, cx| {
            let event = HostEvent::ProjectionChanged {
                project_id: computers.far_project.clone(),
                chat_id: chat.clone(),
            };
            let host_id = HostId::Remote(iid);
            s.handle_host_event_envelope(HostEventEnvelope { host_id, event }, cx);
            s.ensure_thread_list(cx);
        });
    };
    chat_changes(cx);
    let started = std::time::Instant::now();
    while state.read_with(cx, |s, _| status(s)) != Some(Status::Running) {
        assert!(started.elapsed() < Duration::from_secs(60), "never runs");
        let_time_pass(cx);
    }
    computers.online.send_replace(false);
    while rt.is_remote_host_connected(iid) {
        assert!(started.elapsed() < Duration::from_secs(60), "never cut");
        std::thread::sleep(Duration::from_millis(2));
    }
    chat_changes(cx);
    state.update(cx, |s, cx| {
        s.handle_runtime_events(vec![RuntimeEvent::ConnectionChanged], cx);
    });
    for _ in 0..40 {
        let_time_pass(cx);
    }
    assert_eq!(state.read_with(cx, |s, _| status(s)), Some(Status::Running));
}

#[test]
fn a_computer_where_sage_is_open_says_so_while_sage_keeps_trying() {
    after_the_next_try_fails(
        || HelperInTheWay::AppOpen.into(),
        |state| {
            let status = ComputerStatus::of(state, &SagePalette::dark());
            status.is_connecting && status.words == "Share or close Sage there to connect"
        },
    );
}

#[gpui::test]
fn an_open_side_thread_there_stays_in_its_thread(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let computers = two_computers(&[]);
    let (rt, iid) = (&computers.rt, computers.iid);
    let (project, main) = (&computers.far_project, &computers.chat);
    let side = computers.far.create_side_thread(project, main).unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| s.switch_host(HostId::Remote(iid), cx));
    let is_beside_its_main = |s: &WorkbenchState| {
        let row = s.thread_of_chat(main);
        let beside = row.is_some_and(|row| row.side_chats.iter().any(|it| it.chat_id == side));
        beside
            && s.thread_of_chat(&side)
                .is_none_or(|row| row.thread.thread_id == *main)
    };
    wait_for(cx, &state, "the side thread there", is_beside_its_main);
    let id = iid.to_string();
    wait_for(cx, &state, "the threads are kept", |_| {
        let kept = rt.settings().remote_host_threads(&id).unwrap();
        kept.iter().any(|thread| thread.thread_id == side)
    });
    rt.disconnect_remote_host(&id).unwrap();
    let restarted = cx.new(|_| WorkbenchState::new(rt.clone()));
    restarted.read_with(cx, |s, _| {
        let rows = &s.hosts.cached_threads[&iid];
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].side_chats[0].chat_id, side);
    });
}

#[gpui::test]
fn one_notice_answers_a_click_on_a_project_of_a_disconnected_computer(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let computers = two_computers(&[]);
    let (rt, iid) = (&computers.rt, computers.iid);
    let id = iid.to_string();
    rt.disconnect_remote_host(&id).unwrap();
    rt.fail_test_host(
        &id,
        HostConnectError::HelperInTheWay(HelperInTheWay::AppOpen),
    );
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.cache_remote_bootstrap(iid, &computers.snap.bootstrap);
        s.switch_host(HostId::Remote(iid), cx);
        s.open_project_in_agent_async(&computers.far_project, cx);
    });
    wait_for(cx, &state, "an answer", |s| !s.toasts.is_empty());
    state.read_with(cx, |s, _| {
        let said: Vec<_> = s.toasts.iter().map(|toast| &toast.message).collect();
        assert_eq!(said.len(), 1, "{said:?}");
    });
}

#[gpui::test]
fn projects_of_a_disconnected_computer_never_run_here(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let plain = "The remote host is not connected. Connect it, then try again.";
    let computers = two_computers(&[]);
    let (rt, iid, far_project) = (&computers.rt, computers.iid, &computers.far_project);
    let is_refused = |rt: &BackendRuntime| {
        assert_eq!(rt.host_for_project(far_project), HostId::Remote(iid));
        let refused = rt.archive_chat(far_project, &computers.chat).unwrap_err();
        assert_eq!(refused.public_message(), plain);
    };
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, _| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(iid, &computers.snap.bootstrap);
    });
    let settings = rt.settings();
    wait_for(cx, &state, "the threads are kept", |_| {
        !settings
            .remote_host_threads(&iid.to_string())
            .unwrap()
            .is_empty()
    });
    rt.disconnect_remote_host(&iid.to_string()).unwrap();
    is_refused(rt);

    let dir = temp_dir("started again");
    let again = BackendRuntime::open_in(dir.clone()).unwrap();
    let _guard = RuntimeGuard(again.clone(), dir);
    let kept = settings.remote_host_threads(&iid.to_string()).unwrap();
    again
        .upsert_remote_host(sample_record(iid, "Linux box"))
        .unwrap();
    (again.settings())
        .save_remote_host_threads(&iid.to_string(), kept)
        .unwrap();
    let _started = cx.new(|_| WorkbenchState::new(again.clone()));
    is_refused(&again);
    again.delete_remote_host(&iid.to_string()).unwrap();
    assert_eq!(again.host_for_project(far_project), HostId::Local);
}

#[gpui::test]
fn the_shown_access_is_the_access_the_other_computer_has(cx: &mut TestAppContext) {
    use SessionAccessMode::{Ask, ReadOnly, WorkspaceWrite};
    cx.background_executor.allow_parking();
    let modes = [Ask, ReadOnly, WorkspaceWrite].map(|id| AccessModeCapability {
        id,
        label: id.label().into(),
        description: String::new(),
        fallback: false,
        session_mode_id: None,
    });
    let second = HarnessDefinition {
        access_modes: modes.to_vec(),
        ..agent("second", "second-acp")
    };
    let computers = two_computers(&[second]);
    let (rt, iid, chat) = (&computers.rt, computers.iid, &computers.chat);
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.switch_host(HostId::Remote(iid), cx);
        s.apply_remote_resync_snapshot(iid, computers.snap.clone(), cx);
        s.select_chat_in_project(&computers.far_project, chat.clone(), cx);
    });
    wait_for(cx, &state, "the chat opens", |s| {
        s.chat_pages.contains_key(chat) && s.thread_of_chat(chat).is_some()
    });
    let asked = || -> Vec<_> {
        (computers.recorded.lock().unwrap().iter())
            .filter_map(|request| match request {
                HostRequest::SessionOp(SessionOpRequest::SetAccessMode { access_mode, .. }) => {
                    Some(*access_mode)
                }
                _ => None,
            })
            .collect()
    };
    state.update(cx, |s, cx| {
        s.select_access_mode_for_chat(chat, Some(ReadOnly), cx);
        s.select_access_mode_for_chat(chat, Some(Ask), cx);
        s.select_access_mode_for_chat(chat, Some(WorkspaceWrite), cx);
    });
    wait_for(cx, &state, "both changes are sent", |_| asked().len() == 2);
    let_time_pass(cx);
    assert_eq!(
        asked(),
        [ReadOnly, WorkspaceWrite],
        "in order, the last one wins"
    );

    computers.online.send_replace(false);
    wait_for(cx, &state, "the connection is cut", |_| {
        !rt.is_remote_host_connected(iid)
    });
    state.update(cx, |s, cx| {
        s.select_access_mode_for_chat(chat, Some(ReadOnly), cx);
        assert_eq!(s.effective_access_mode_for(chat, false), ReadOnly);
    });
    wait_for(cx, &state, "the refused change is told", |s| {
        !s.toasts.is_empty()
    });
    state.read_with(cx, |s, _| {
        assert_eq!(s.effective_access_mode_for(chat, false), WorkspaceWrite);
    });
}

#[gpui::test]
fn the_saved_access_of_a_remote_chat_never_widens(cx: &mut TestAppContext) {
    use SessionAccessMode::{Ask, Auto, ReadOnly};
    cx.background_executor.allow_parking();
    let mode = |id: SessionAccessMode| AccessModeCapability {
        id,
        label: id.label().into(),
        description: String::new(),
        fallback: id == Auto,
        session_mode_id: None,
    };
    let second = HarnessDefinition {
        access_modes: [ReadOnly, Ask, Auto].map(mode).to_vec(),
        ..agent("second", "second-acp")
    };
    let computers = two_computers(&[second]);
    let (rt, far, project) = (&computers.rt, &computers.far, &computers.far_project);
    let used = &computers.chat;
    let [draft, plain] = [0, 1].map(|_| far.create_chat(project).unwrap());
    for (chat, mode) in [(used, Ask), (&draft, ReadOnly)] {
        let binding = Some("second-acp");
        let engine = far.engine();
        engine
            .set_chat_access_mode(project, chat, binding, mode)
            .unwrap();
    }
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let mut snap = computers.snap.clone();
    snap.bootstrap = far.bootstrap().unwrap();
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.switch_host(HostId::Remote(computers.iid), cx);
        s.apply_remote_resync_snapshot(computers.iid, snap, cx);
    });
    for (chat, saved) in [(used, Ask), (&draft, ReadOnly), (&plain, Ask)] {
        state.update(cx, |s, cx| {
            s.select_chat_in_project(project, chat.clone(), cx);
            assert!(!s.chat_pages.contains_key(chat));
            let early = s.dispatch_prompt_to_chat(Some(chat.clone()), "Go".into(), false, cx);
            assert!(early.is_err(), "not before the {saved:?} is known");
        });
        wait_for(cx, &state, "the chat opens", |s| {
            s.chat_pages.contains_key(chat)
        });
        state.read_with(cx, |s, _| {
            assert_eq!(s.effective_access_mode_for(chat, false), saved);
        });
    }
    computers.online.send_replace(false);
    wait_for(cx, &state, "the connection is cut", |_| {
        !rt.is_remote_host_connected(computers.iid)
    });
    for (chat, chosen, kept) in [(&draft, Auto, ReadOnly), (&plain, ReadOnly, Ask)] {
        state.update(cx, |s, cx| {
            s.toasts.clear();
            s.select_access_mode_for_chat(chat, Some(chosen), cx);
        });
        wait_for(cx, &state, "the refused change is told", |s| {
            !s.toasts.is_empty()
        });
        state.read_with(cx, |s, _| {
            assert_eq!(s.effective_access_mode_for(chat, false), kept);
        });
    }
}

#[gpui::test]
fn a_remote_project_brings_what_its_computer_knows(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let computers = two_computers(&[]);
    let (rt, far) = (&computers.rt, &computers.far);
    let (project, chat) = (&computers.far_project, &computers.chat);
    let host = HostId::Remote(computers.iid);
    let root_id = far.bootstrap().unwrap().project.unwrap().roots[0]
        .id
        .clone();
    let file = ResourceRef {
        root_id,
        relative_path: "a.txt".into(),
    };
    fs::write(computers.far_repo.join("a.txt"), "new\n").unwrap();
    let prompt = r#"{"kind":"text","payload":{"text":"Find the marmalade"}}"#;
    let conn = far.engine().database().write_connection().unwrap();
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
           origin,kind,lifecycle,external_item_id,payload_json,payload_bytes,payload_digest,
           revision,created_at,updated_at,terminal_at)
         VALUES('i','{project}','{chat}','s-{chat}','t-{chat}',1,1,'primary','text','completed',
           'i','{prompt}',length('{prompt}'),printf('%064d',0),0,5,5,5);
         INSERT INTO acp_file_change_snapshots(item_id,project_id,chat_id,session_id,turn_id,
           runtime_epoch,diff_ordinal,snapshot_revision,root_id,relative_path,old_blob,new_blob,
           old_bytes,new_bytes,content_digest,created_at)
         VALUES('i','{project}','{chat}','s-{chat}','t-{chat}',1,0,1,'{}','a.txt',
           CAST('old' AS BLOB),CAST('new' AS BLOB),3,3,printf('%064d',0),5);
         PRAGMA foreign_keys=ON;",
        file.root_id
    ))
    .unwrap();
    drop(conn);
    rt.bootstrap_for_host(host).unwrap();

    let edits = rt.file_edits(project, &file, 10).unwrap();
    assert_eq!(edits.len(), 1, "the timeline lists the agent's edit");
    let nothing = Err(sage_core::error::AppError::InvalidRequest("no Git".into()));
    let (diff, is_saved) = rt.chat_diff(project, &(chat.clone(), None), &file, nothing);
    assert!(is_saved && !diff.unwrap().hunks.is_empty());

    let find = || rt.search_chat_texts(host, vec![project.clone()], "marmalade");
    let started = std::time::Instant::now();
    while find().unwrap()[0].1.0.is_empty() {
        assert!(started.elapsed() < Duration::from_secs(30), "never found");
    }

    let is_pinned = || {
        let projects = far.bootstrap().unwrap().projects;
        let mut chats = projects.iter().flat_map(|project| &project.rail_chats);
        chats.any(|listed| listed.id == *chat && listed.pinned)
    };
    assert!(!is_pinned());
    rt.ensure_chat_pinned_for_host(host, project, chat).unwrap();
    assert!(is_pinned());

    let urls = ["https://github.invalid/acme/app/pull/7".to_owned()];
    rt.link_chat_pull_requests(host, chat, &urls);
    let started = std::time::Instant::now();
    while !rt.linked_pull_requests(host).contains_key(chat) {
        assert!(started.elapsed() < Duration::from_secs(30), "never linked");
        std::thread::sleep(Duration::from_millis(5));
    }

    let opened = far.open_editor_document(project, &file).unwrap();
    let kept = BufferSnapshotRequest {
        resource: file.clone(),
        base: opened.base,
        line_ending: opened.line_ending,
        encoding: opened.encoding,
        content: "not saved\n".into(),
        revision: 1,
    };
    let latest = std::sync::atomic::AtomicU64::new(1);
    far.engine()
        .keep_unsaved_text(project, kept, &latest)
        .unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(computers.iid, &computers.snap.bootstrap);
        s.switch_host(host, cx);
    });
    wait_for(cx, &state, "the file is marked unsaved", |s| {
        s.has_dirty_editor_tab(project, &file)
    });
}

#[gpui::test]
fn a_ready_worktree_opens_on_the_computer_that_has_it(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let computers = two_computers(&[]);
    let (rt, iid) = (&computers.rt, computers.iid);
    let folder = computers.far_repo.with_file_name("beside");
    fs::create_dir_all(&folder).unwrap();
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(iid, &computers.snap.bootstrap);
        assert!(s.active_host_id().is_local());
        let start = MessageAction::StartThreadIn(HostId::Remote(iid), folder.clone());
        s.run_message_action(0, &start, cx);
    });
    let is_there = |s: &WorkbenchState| {
        let project = s.active_project.as_ref();
        project.is_some_and(|project| project.name == "beside") && s.active_chat_id.is_some()
    };
    wait_for(cx, &state, "the new thread is there", is_there);
    let project = state.read_with(cx, |s, _| {
        assert_eq!(s.active_host_id(), HostId::Remote(iid));
        s.active_project.as_ref().unwrap().id.clone()
    });
    let started = |rt: &BackendRuntime| {
        let projects = rt.bootstrap().unwrap().projects;
        let project = projects.into_iter().find(|listed| listed.id == project);
        project.map(|project| project.rail_chats.len())
    };
    assert_eq!(started(&computers.far), Some(1));
    assert_eq!(started(rt), None);

    state.update(cx, |s, cx| {
        let root_id = s.active_project.as_ref().unwrap().roots[0].id.clone();
        let relative_path = "a.txt".into();
        s.open_file_tab(
            ResourceRef {
                root_id,
                relative_path,
            },
            cx,
        );
        assert_eq!(s.editor_tabs.len(), 1);
        s.select_chat_in_project(&computers.far_project, computers.chat.clone(), cx);
    });
    wait_for(cx, &state, "the Editor follows the thread", |s| {
        s.editor_tabs.is_empty()
    });

    let here = computers.rt.bootstrap().unwrap().projects.len();
    let own_folder = folder.with_file_name("own");
    fs::create_dir_all(&own_folder).unwrap();
    state.update(cx, |s, cx| {
        let open = MessageAction::OpenWorktree(HostId::Local, own_folder);
        s.run_message_action(0, &open, cx);
        assert!(s.active_host_id().is_local());
    });
    assert_eq!(rt.bootstrap().unwrap().projects.len(), here + 1);
}

#[gpui::test]
fn a_terminal_there_says_when_the_connection_is_lost_and_when_it_has_ended(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    cx.update(gpui_component::init);
    let computers = two_computers(&[]);
    let (rt, iid) = (computers.rt.clone(), computers.iid);
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let (_view, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    state.update(vcx, |s, cx| {
        s.complete_onboarding(cx);
        s.refresh_host_registry();
        s.apply_remote_resync_snapshot(iid, computers.snap.clone(), cx);
        s.switch_host(HostId::Remote(iid), cx);
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
        s.terminal_open = true;
        cx.notify();
    });
    let mut wait_until = |selector: &'static str, is_shown: bool| {
        let give_up = std::time::Instant::now() + Duration::from_secs(60);
        while vcx.debug_bounds(selector).is_some() != is_shown {
            assert!(
                std::time::Instant::now() < give_up,
                "{selector}: {is_shown}"
            );
            let_time_pass(vcx);
            vcx.update(|w, cx| w.draw(cx).clear(cx));
        }
    };
    wait_until("term-tab-close-1", true);
    wait_until("term-starting-state", false);
    computers.online.send_replace(false);
    wait_until("term-not-connected", true);
    let id = iid.to_string();
    rt.disconnect_remote_host(&id).unwrap();
    wait_until("term-process-exited", false);
    wait_until("term-not-connected", true);
    computers.connect_again();
    wait_until("term-not-connected", false);
    wait_until("term-process-exited", false);
    let engine = computers.far.engine();
    assert_eq!(engine.active_pty_count(), 1, "the same shell goes on");
    engine.close_all_remote_terminals();
    rt.disconnect_remote_host(&id).unwrap();
    computers.connect_again();
    wait_until("term-process-exited", true);
}

#[gpui::test]
fn a_terminal_closed_while_its_computer_is_away_ends_there(cx: &mut TestAppContext) {
    let computers = two_computers(&[]);
    let (rt, iid) = (&computers.rt, computers.iid);
    let host_id = HostId::Remote(iid);
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let wait_until = |what: &str, is_so: &dyn Fn() -> bool| {
        let started = std::time::Instant::now();
        while !is_so() {
            assert!(started.elapsed() < Duration::from_secs(60), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    for disconnects in [true, false] {
        let project = computers.far_project.clone();
        let open = rt.open_terminal_for_host(host_id, project, None, 80, 24, None);
        let (handle, ..) = rt.tokio_handle().block_on(open).unwrap();
        computers.online.send_replace(false);
        if disconnects {
            rt.disconnect_remote_host(&iid.to_string()).unwrap();
        }
        wait_until("cut", &|| !rt.is_remote_host_connected(iid));
        (rt.tokio_handle()).block_on(rt.close_terminal_for_host(host_id, handle));
        assert_eq!(computers.far.engine().active_pty_count(), 1);
        if disconnects {
            computers.connect_again();
        } else {
            computers.online.send_replace(true);
            wait_until("back", &|| rt.is_remote_host_connected(iid));
            state.update(cx, |s, cx| {
                s.handle_runtime_events(vec![RuntimeEvent::ConnectionChanged], cx);
            });
        }
        let engine = computers.far.engine();
        wait_until("the shell ends", &|| engine.active_pty_count() == 0);
    }
}

#[gpui::test]
fn git_changes_there_are_followed_after_disconnect_and_connect(cx: &mut TestAppContext) {
    let computers = two_computers(&[]);
    let (rt, iid) = (&computers.rt, computers.iid);
    let project = &computers.far_project;
    let status = |elapsed_ms: u64| ProjectRepositoryStatus {
        roots: Vec::new(),
        child_repos: Vec::new(),
        truncated: false,
        elapsed_ms,
    };
    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let resync = |cx: &mut TestAppContext, number: u64| {
        let snap = ResyncSnapshot {
            repo_state: Some(status(number)),
            ..computers.snap.clone()
        };
        state.update(cx, |s, cx| s.apply_remote_resync_snapshot(iid, snap, cx));
    };
    let shown_after = |cx: &mut TestAppContext, number: u64| {
        rt.store_remote_repo_snapshot(iid, project, status(number));
        let changed = RuntimeEvent::Local(BackendEvent::RepoStateChanged {
            project_id: Some(project.clone()),
        });
        state.update(cx, |s, cx| {
            s.handle_runtime_events(vec![changed], cx);
            s.repositories.elapsed_ms
        })
    };
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.switch_host(HostId::Remote(iid), cx);
    });
    resync(cx, 1);
    let first = rt.repo_stamps(project);
    for number in 2..5 {
        assert_eq!(shown_after(cx, number), number);
    }
    rt.disconnect_remote_host(&iid.to_string()).unwrap();
    resync(cx, 5);
    assert_ne!(rt.repo_stamps(project), first, "stashes are read again");
    assert_eq!(shown_after(cx, 6), 6);
}

#[gpui::test]
fn a_computer_that_still_looks_for_its_agents_is_not_loaded_over_and_over(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let looking = HarnessDefinition {
        install_state: "detecting".into(),
        ..agent("second", "second-acp")
    };
    let computers = two_computers(&[looking]);
    let host_id = HostId::Remote(computers.iid);
    let state = cx.new(|_| WorkbenchState::new(computers.rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.switch_host(host_id, cx);
    });
    wait_for(cx, &state, "the agents", |s| !s.harnesses.is_empty());
    computers.recorded.lock().unwrap().clear();
    for _ in 0..10 {
        state.update(cx, |s, cx| {
            let event = HostEvent::HarnessesUpdated;
            s.handle_host_event_envelope(HostEventEnvelope { host_id, event }, cx);
        });
    }
    let count = |is_it: fn(&HostRequest) -> bool| {
        let asked = computers.recorded.lock().unwrap();
        let reads = asked.iter().map(|request| the_read(request.clone()).1);
        reads.filter(is_it).count()
    };
    let loads = || count(|it| matches!(it, HostRequest::ResyncSnapshot { .. }));
    wait_for(cx, &state, "both loads", |_| loads() >= 2);
    assert_eq!(loads(), 2, "once, and once for what changed meanwhile");
    let searches = count(|it| matches!(it, HostRequest::DiscoverHarnesses { .. }));
    assert_eq!(searches, 0, "that host already looks");
}

#[gpui::test]
fn a_file_there_that_was_not_read_never_counts_as_changed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    cx.update(register_keybindings);
    let computers = two_computers(&[]);
    let file = computers.far_repo.join("a.txt");
    fs::write(&file, "one\n").unwrap();
    let state = cx.new(|_| WorkbenchState::new(computers.rt.clone()));
    let (view, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    state.update(vcx, |s, cx| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(computers.iid, &computers.snap.bootstrap);
        s.switch_host(HostId::Remote(computers.iid), cx);
        s.set_window_mode(WorkbenchWindowMode::Editor, cx);
    });
    let settle = |vcx: &mut gpui::VisualTestContext| {
        for _ in 0..80 {
            let_time_pass(vcx);
            vcx.update(|w, cx| w.draw(cx).clear(cx));
        }
    };
    settle(vcx);
    state.update(vcx, |s, cx| {
        let project = s.active_project.as_ref().unwrap();
        let resource = ResourceRef {
            root_id: project.roots[0].id.clone(),
            relative_path: "a.txt".into(),
        };
        s.open_file_tab(resource, cx);
    });
    settle(vcx);
    let text = |vcx: &mut gpui::VisualTestContext| {
        view.read_with(vcx, |view, cx| {
            view.editor_view().read(cx).active_code_text(cx).unwrap()
        })
    };
    assert_eq!(text(vcx), "one\n");

    let fail_to_read = |vcx: &mut gpui::VisualTestContext| {
        computers.failing_reads.store(1000, Relaxed);
        state.update(vcx, |s, cx| {
            s.git_revision += 1;
            cx.notify();
        });
        settle(vcx);
    };
    fs::write(&file, "two\n").unwrap();
    fail_to_read(vcx);
    assert!(vcx.debug_bounds("code-save-as").is_none());
    let again = vcx.debug_bounds("code-read-again").unwrap();
    computers.failing_reads.store(0, Relaxed);
    vcx.simulate_click(again.center(), Modifiers::default());
    settle(vcx);
    assert_eq!(text(vcx), "two\n");
    assert!(vcx.debug_bounds("code-read-again").is_none());

    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_click(body.center(), Modifiers::default());
    vcx.simulate_keystrokes("secondary-home x");
    fail_to_read(vcx);
    assert!(vcx.debug_bounds("code-read-again").is_some());
    vcx.simulate_keystrokes("secondary-s");
    settle(vcx);
    assert_eq!(fs::read_to_string(&file).unwrap(), "xtwo\n");
    assert!(vcx.debug_bounds("code-read-again").is_none());
}

fn seed_open_permission_request(
    rt: &BackendRuntime,
    project: &str,
    chat: &str,
    request_id: &str,
    at: i64,
) {
    let payload = r#"{"kind":"permissionRequest","payload":{"category":"execute","summary":"npm test","offeredOptionKinds":["allow_once"],"alwaysAllowScopes":[]}}"#;
    let digest = sage_acp_store::hex_digest(payload.as_bytes());
    let binding_digest = "a".repeat(64);
    let conn = rt.engine().database().write_connection().unwrap();
    conn.execute_batch(&format!(
        "PRAGMA foreign_keys=OFF;
         INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
           client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
         VALUES('t-req-{chat}','{project}','{chat}','s-{chat}',1,3,'t-req-{chat}','running',
           'correlated',1,{at},{at},NULL);
         INSERT INTO items(id,project_id,chat_id,session_id,turn_id,runtime_epoch,ordinal,
           origin,kind,lifecycle,tool_state,external_item_id,payload_json,payload_bytes,
           payload_digest,revision,created_at,updated_at,terminal_at)
         VALUES('{request_id}','{project}','{chat}','s-{chat}','t-req-{chat}',1,1,'primary',
           'permissionRequest','started','waitingForApproval','{request_id}','{payload}',
           length(CAST('{payload}' AS BLOB)),'{digest}',0,{at},{at},NULL);
         INSERT INTO server_requests(id,project_id,chat_id,session_id,turn_id,runtime_epoch,
           binding_digest,external_request_id,kind,payload_digest_version,payload_digest,state,
           normalized_payload_json,revision,created_at,updated_at)
         VALUES('{request_id}','{project}','{chat}','s-{chat}','t-req-{chat}',1,'{binding_digest}',
           '{request_id}','permission',1,'{digest}','received','{payload}',0,{at},{at});
         PRAGMA foreign_keys=ON;"
    ))
    .unwrap();
}

#[gpui::test]
fn multi_host_side_threads_stay_coherent_across_filters_restart_and_open(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(gpui_component::init);
    cx.update(register_keybindings);
    let computers = two_computers(&[]);
    let (rt, iid) = (&computers.rt, computers.iid);
    let remote = HostId::Remote(iid);
    let parent = rt.create_chat(&computers.project).unwrap();
    rt.rename_chat(&computers.project, &parent, "Parent on Local")
        .unwrap();
    seed_turn(rt, &computers.project, &parent, "first-acp", "completed");

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let (_view, vcx) =
        cx.add_window_view(|window, cx| WorkbenchView::new(state.clone(), window, cx));
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    let settle_view = |vcx: &mut VisualTestContext| {
        vcx.executor().advance_clock(Duration::from_secs(2));
        for _ in 0..40 {
            let_time_pass(vcx);
            vcx.update(|w, cx| w.draw(cx).clear(cx));
        }
    };
    state.update(vcx, |s, cx| {
        s.refresh_host_registry();
        s.cache_remote_bootstrap(iid, &computers.snap.bootstrap);
        s.open_chat_of_host(HostId::Local, &computers.project, parent.clone(), cx);
    });
    settle_view(vcx);
    state.update(vcx, |s, cx| {
        s.start_side_thread_on_host(remote, cx);
    });
    settle_view(vcx);

    let remote_side = state.read_with(vcx, |s, _| {
        let row = s.thread_of_chat(&parent).expect("parent row");
        let side = row
            .side_chats
            .iter()
            .find(|side| side.host_id == remote)
            .expect("cross-host side thread attached");
        assert_eq!(s.host_id_for_chat(&side.chat_id), remote);
        side.chat_id.clone()
    });
    computers
        .far
        .rename_chat(&computers.far_project, &remote_side, "Side on Remote")
        .unwrap();
    seed_turn(
        &computers.far,
        &computers.far_project,
        &remote_side,
        "side-acp",
        "interrupted",
    );
    let nested_side = computers
        .far
        .create_side_thread(&computers.far_project, &remote_side)
        .unwrap();
    seed_turn(
        &computers.far,
        &computers.far_project,
        &nested_side,
        "side-acp",
        "completed",
    );

    let far_other_dir = computers.far_repo.parent().unwrap().join("other");
    fs::create_dir_all(&far_other_dir).unwrap();
    let far_other = computers
        .far
        .create_project(&far_other_dir)
        .unwrap()
        .project
        .unwrap()
        .id;
    let other_parent = computers.far.create_chat(&far_other).unwrap();
    computers
        .far
        .rename_chat(&far_other, &other_parent, "Parent in Other")
        .unwrap();
    seed_turn(
        &computers.far,
        &far_other,
        &other_parent,
        "second-acp",
        "completed",
    );
    state.update(vcx, |s, cx| {
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::Resync,
            },
            cx,
        );
        s.open_chat_of_host(remote, &far_other, other_parent.clone(), cx);
    });
    settle_view(vcx);
    state.update(vcx, |s, cx| {
        s.start_side_thread_on_host(HostId::Local, cx);
    });
    settle_view(vcx);
    let orphan_side = state.read_with(vcx, |s, _| {
        assert_eq!(s.active_host_id(), HostId::Local);
        let side_id = s.active_chat_id.clone().expect("projectless side chat");
        let active_pid = s
            .active_project
            .as_ref()
            .expect("active project")
            .id
            .clone();
        assert_ne!(active_pid, computers.project);
        assert!(s.chat_pages.contains_key(&side_id));
        let row = s.thread_of_chat(&other_parent).expect("other parent row");
        let side = row
            .side_chats
            .iter()
            .find(|c| c.chat_id == side_id)
            .expect("projectless side attached");
        assert_eq!(side.project_id, active_pid);
        side_id
    });

    let click_el = |vcx: &mut VisualTestContext, selector: &'static str| {
        let bounds = vcx.debug_bounds(selector).expect(selector);
        vcx.simulate_click(bounds.center(), Modifiers::default());
        settle_view(vcx);
    };
    let restarted = cx.new(|_| WorkbenchState::new(rt.clone()));
    let (_view2, vcx2) =
        cx.add_window_view(|window, cx| WorkbenchView::new(restarted.clone(), window, cx));
    vcx2.simulate_resize(size(px(1280.0), px(800.0)));
    restarted.update(vcx2, |s, cx| {
        s.refresh_host_registry();
        s.switch_host(remote, cx);
        s.open_surface_page(SurfacePage::Threads, cx);
    });
    settle_view(vcx2);

    restarted.read_with(vcx2, |s, _| {
        let row = s.thread_of_chat(&parent).expect("parent after restart");
        assert_eq!(row.host_id, HostId::Local);
        assert!(
            row.side_chats
                .iter()
                .any(|side| side.chat_id == remote_side && side.host_id == remote)
        );
        assert!(
            row.side_chats
                .iter()
                .any(|side| side.chat_id == nested_side && side.host_id == remote)
        );
        assert_eq!(s.host_id_for_chat(&remote_side), remote);
        let other = s
            .thread_of_chat(&other_parent)
            .expect("other after restart");
        assert!(
            other
                .side_chats
                .iter()
                .any(|side| side.chat_id == orphan_side && side.host_id == HostId::Local)
        );
    });

    restarted.update(vcx2, |s, cx| {
        s.switch_host(HostId::Local, cx);
        let opened = s.open_chat_in_agent(&computers.project, remote_side.clone(), cx);
        assert!(opened);
    });
    settle_view(vcx2);
    restarted.read_with(vcx2, |s, _| {
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);
        assert_eq!(s.active_host_id(), remote);
        assert_eq!(s.active_chat_id.as_deref(), Some(remote_side.as_str()));
    });

    restarted.update(vcx2, |s, cx| {
        s.switch_host(HostId::Local, cx);
        s.open_surface_page(SurfacePage::Threads, cx);
    });
    settle_view(vcx2);

    let expand_btn: &'static str = format!("thread-expand-{parent}").leak();
    let side_row: &'static str = format!("thread-row-{remote_side}").leak();
    let side_host: &'static str = format!("side-thread-host-{remote_side}").leak();
    click_el(vcx2, "threads-host");
    click_el(vcx2, format!("threads-host-{remote}").leak());
    assert!(vcx2.debug_bounds(expand_btn).is_some());
    click_el(vcx2, "threads-filter-interrupted");
    assert!(vcx2.debug_bounds(expand_btn).is_some());
    click_el(vcx2, expand_btn);
    assert!(vcx2.debug_bounds(side_row).is_some());
    assert!(vcx2.debug_bounds(side_host).is_some());

    click_el(vcx2, side_row);
    restarted.read_with(vcx2, |s, _| {
        assert_eq!(s.window_mode, WorkbenchWindowMode::Agent);
        assert_eq!(s.active_host_id(), remote);
        assert_eq!(s.active_chat_id.as_deref(), Some(remote_side.as_str()));
    });

    restarted.update(vcx2, |s, cx| {
        s.set_done(&parent, true, cx);
        assert!(s.done_chat_ids.contains(&parent));
    });
    let later = sage_core::time::now_millis() + 60_000;
    computers
        .far
        .engine()
        .database()
        .write_connection()
        .unwrap()
        .execute_batch(&format!(
            "PRAGMA foreign_keys=OFF;
             INSERT INTO turns(id,project_id,chat_id,session_id,runtime_epoch,ordinal,
               client_intent_id,state,delivery_state,revision,created_at,updated_at,terminal_at)
             VALUES('t-done-{remote_side}','{proj}','{remote_side}','s-{remote_side}',1,2,
               't-done-{remote_side}','completed','correlated',1,{later},{later},{later});
             PRAGMA foreign_keys=ON;",
            proj = computers.far_project
        ))
        .unwrap();
    restarted.update(vcx2, |s, cx| {
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::ProjectionChanged {
                    project_id: computers.far_project.clone(),
                    chat_id: remote_side.clone(),
                },
            },
            cx,
        );
        s.ensure_thread_list(cx);
    });
    settle_view(vcx2);
    restarted.read_with(vcx2, |s, _| {
        assert!(!s.done_chat_ids.contains(&parent));
    });

    let req_id = Uuid::new_v4().to_string();
    seed_open_permission_request(
        &computers.far,
        &computers.far_project,
        &remote_side,
        &req_id,
        later + 1_000,
    );
    restarted.update(vcx2, |s, cx| {
        s.switch_host(HostId::Local, cx);
        s.open_surface_page(SurfacePage::Threads, cx);
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::Resync,
            },
            cx,
        );
    });
    settle_view(vcx2);
    restarted.read_with(vcx2, |s, _| {
        assert!(
            s.open_requests_for_host(remote)
                .is_some_and(|r| r.waiting().any(|q| q.request_id.as_str() == req_id))
        );
    });
    click_el(vcx2, "threads-filter-inbox");
    vcx2.simulate_keystrokes("escape home space");
    settle_view(vcx2);
    assert!(vcx2.debug_bounds("peek").is_some());
    assert!(vcx2.debug_bounds("peek-choice-0").is_some());
    vcx2.executor().advance_clock(Duration::from_secs(2));
    click_el(vcx2, "peek-choice-0");
    vcx2.executor().advance_clock(Duration::from_secs(10));
    settle_view(vcx2);
    assert!(computers.recorded.lock().unwrap().iter().any(|r| matches!(
        r,
        HostRequest::ResolvePermission { request_id, .. } if request_id.as_str() == req_id
    )));

    rt.archive_chat_for_host(remote, &far_other, &other_parent)
        .unwrap();
    assert!(
        rt.settings()
            .cross_host_side_threads()
            .unwrap()
            .iter()
            .any(|l| l.parent_thread_id == other_parent && l.chat_id == orphan_side)
    );
    restarted.update(vcx2, |s, cx| {
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::Resync,
            },
            cx,
        );
        s.open_surface_page(SurfacePage::Archive, cx);
    });
    settle_view(vcx2);
    click_el(vcx2, format!("surface-delete-{other_parent}").leak());
    click_el(vcx2, format!("archive-delete-{other_parent}-ok").leak());
    assert!(
        rt.settings()
            .cross_host_side_threads()
            .unwrap()
            .iter()
            .all(|l| l.parent_thread_id != other_parent && l.chat_id != orphan_side)
    );
    restarted.read_with(vcx2, |s, _| {
        assert!(s.thread_of_chat(&orphan_side).is_none());
    });
}
