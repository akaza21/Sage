//! Lean black-box contract tests for Milestone M3 (End-to-End Frontend Host Integration — R3).
//!
//! Contracts locked in:
//! 1. `HostRouter` routes `HostId::Local` vs unconnected `HostId::Remote` without escape hatches,
//!    `validate_desktop_external_url` enforces strict `http(s)` safety, and `Comparison::RemoteFile` holds `HostScoped<RemotePath>`.
//! 2. `WorkbenchState` isolates per-host workspaces across `switch_host` and routes background `HostEventEnvelope`s
//!    to inactive `HostWorkspaceMap` entries without mutating the active host.
//! 3. Surface host switchers (`surface-rail-device`, `now-host-switcher`, `"Add new host…"` -> Add Host form),
//!    `Grouping::Host` (`"By host"`), `HostFilter` (`threads-host`), and `SavedThreadView.host_filter` persistence work end-to-end.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{AppContext as _, Modifiers, TestAppContext, px, size};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{
    RuntimeEpoch, SageAgentSessionId, SageChatId, SageProjectId, SageServerRequestId, SageTurnId,
};
use sage_acp_protocol::permissions::PermissionDecision;
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::harness::{HarnessDefinition, HarnessTransport};
use sage_domain::project::{AgentRailChat, BootstrapSnapshot, ProjectListItem, ProjectSummary};
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::event::{
    BrowserCommandOwner, BrowserTabLifecycleAction, HostBrowserCommand, HostBrowserRequest,
    HostBrowserScope, HostEvent, HostEventEnvelope,
};
use sage_host_protocol::frame::{HostCapabilities, PROTOCOL_VERSION, WireFrame};
use sage_host_protocol::id::{
    HostId, HostInstanceId, HostScoped, RemoteArch, RemoteOsKind, RemotePath, RemoteServerKind,
};
use sage_host_protocol::route::RouteKind;
use sage_host_protocol::route::SshTarget;
use sage_host_protocol::rpc::{
    BrowserTabSyncEvent, HostBrowserFailure, HostBrowserResultData, HostRequest, HostResponse,
    RemoteBrowserTabState, ResyncSnapshot,
};
use sage_remote_transport::TransportError;
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
};
use sage_remote_transport::ssh_transport::{read_ssh_wire_frame, write_ssh_wire_frame};
use sage_workbench_store::{
    CleanupScope, IdleShutdownPolicy, RemoteHostOsKind, RemoteHostRecord, RemoteHostRoute,
    RemoteHostSshTarget, SavedThreadView,
};
use uuid::Uuid;

use sage_gpui::runtime::BackendRuntime;
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::{
    Comparison, PendingSendTurn, PermissionTarget, RightPaneLens, SettingsSection, SurfacePage,
    WorkbenchState, validate_desktop_external_url,
};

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
                transition_epoch: 0,
                projects: vec![ProjectListItem {
                    id: "rem-p1".into(),
                    name: "Remote Repo".into(),
                    parent_path: None,
                    root_count: 1,
                    last_opened_at: 2_000,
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
                    }],
                    rail_archived: Vec::new(),
                }],
                unscoped_chats: Vec::new(),
                project: None,
                tabs: Vec::new(),
                archived_chats: Vec::new(),
                active_tab_id: None,
                selected_root_id: None,
                selected_resource: None,
                harnesses: Vec::new(),
                session_id: None,
                selected_harness_id: None,
                selected_model_id: None,
                messages: Vec::new(),
                turn_changes: Vec::new(),
                recovered_buffers: Vec::new(),
                recovery_notice: None,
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

    // Host switcher popover -> "Add new host…" opens RemoteHosts directly into Add Host form.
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
            .map(|r| (&r.thread.thread_id, r.host_id, r.offline_cached))
            .collect();
        assert!(
            rows.iter()
                .any(|r| r.thread.thread_id == local_cid && r.host_id == HostId::Local),
            "missing local {local_cid} in {summary:?}"
        );
        assert!(
            rows.iter().any(|r| r.thread.thread_id == "rem-chat-1"
                && r.host_id == remote
                && r.offline_cached),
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
    click(vcx, "threads-grouping");
    click(vcx, "threads-grouping-By host");
    assert!(vcx.debug_bounds("lane-host-local").is_some());
    let remote_lane: &'static str = format!("lane-host-{remote}").leak();
    assert!(vcx.debug_bounds(remote_lane).is_some());
}

struct MockRemoteConnector {
    host_id: HostInstanceId,
    recorded: Arc<Mutex<Vec<HostRequest>>>,
    snap: ResyncSnapshot,
    active_tabs: Arc<Mutex<Vec<RemoteBrowserTabState>>>,
}

impl TransportConnector for MockRemoteConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let host_id = self.host_id;
        let recorded = Arc::clone(&self.recorded);
        let snap = self.snap.clone();
        let active_tabs = Arc::clone(&self.active_tabs);
        Box::pin(async move {
            let (client_io, server_io) = tokio::io::duplex(256 * 1024);
            let (mut sr, mut sw) = tokio::io::split(server_io);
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
                        ..Default::default()
                    },
                    resume_event_seq: 0,
                    replay_available: true,
                };
                let _ = write_ssh_wire_frame(&mut sw, &ack, true).await;
                while let Ok(Some(frame)) = read_ssh_wire_frame(&mut sr, &mut asm).await {
                    match frame {
                        WireFrame::Ping { nonce } => {
                            let _ = write_ssh_wire_frame(&mut sw, &WireFrame::Pong { nonce }, true)
                                .await;
                        }
                        WireFrame::RpcRequest {
                            req_id, payload, ..
                        } => {
                            recorded.lock().unwrap().push(payload.clone());
                            let res = match payload {
                                HostRequest::ResyncSnapshot { .. } => {
                                    let mut out = snap.clone();
                                    out.active_browser_tabs = active_tabs.lock().unwrap().clone();
                                    Ok(HostResponse::ResyncSnapshot(Box::new(out)))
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
                                HostRequest::ListOpenRequests => {
                                    Ok(HostResponse::OpenRequests(vec![]))
                                }
                                _ => Ok(HostResponse::Ack),
                            };
                            let _ = write_ssh_wire_frame(
                                &mut sw,
                                &WireFrame::RpcResponse {
                                    req_id,
                                    result: res,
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
            transition_epoch: 0,
            projects: vec![ProjectListItem {
                id: "rem-p1".into(),
                name: "Remote Repo".into(),
                parent_path: None,
                root_count: 1,
                last_opened_at: 1000,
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
                }],
                rail_archived: Vec::new(),
            }],
            unscoped_chats: Vec::new(),
            project: Some(ProjectSummary {
                is_internal: false,
                id: "rem-p1".into(),
                name: "Remote Repo".into(),
                roots: Vec::new(),
            }),
            tabs: Vec::new(),
            archived_chats: Vec::new(),
            active_tab_id: Some("rem-c1".into()),
            selected_root_id: None,
            selected_resource: None,
            harnesses: Vec::new(),
            session_id: None,
            selected_harness_id: Some("codex".into()),
            selected_model_id: None,
            messages: Vec::new(),
            turn_changes: Vec::new(),
            recovered_buffers: Vec::new(),
            recovery_notice: None,
        },
        open_requests: Vec::new(),
        visible_pages: Vec::new(),
        harnesses: vec![HarnessDefinition {
            id: "codex".into(),
            name: "Codex".into(),
            description: "Codex test harness".into(),
            install_state: "available".into(),
            source: "builtin".into(),
            transport: HarnessTransport::Acp,
            binding_id: Some("codex-acp".into()),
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
        }],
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
        client_id: "c1".into(),
        project_id: pid.clone(),
        chat_id: cid.clone(),
        session_id: SageAgentSessionId::parse("sess-1").unwrap(),
        turn_id: SageTurnId::parse("turn-1").unwrap(),
        runtime_epoch: RuntimeEpoch::new(1).unwrap(),
    };
    state.update(cx, |s, cx| {
        assert_eq!(s.active_host_id(), remote);
        assert_eq!(s.harnesses.len(), 1);
        s.dispatch_prompt_to_chat(Some("rem-c1".into()), "hello remote".into(), false, cx)
            .expect("remote dispatch");

        let target = PermissionTarget {
            project_id: pid,
            chat_id: cid,
            session_id: owner.session_id.clone(),
            turn_id: owner.turn_id.clone(),
            runtime_epoch: RuntimeEpoch::new(1).unwrap(),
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
