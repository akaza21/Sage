//! Lean black-box regression contracts for M3 Shard 3 review fixes.
//!
//! Contracts locked in:
//! 1. Per-host `max_access_mode` clamps requested modes downward without capping explicit `FullAccess`.
//! 2. Deleting an active remote host switches to `HostId::Local` + clears caches; renaming bumps `hosts_revision`.
//! 3. Dropping an active remote host falls back to cached offline rows without error; `switch_host` preserves
//!    in-flight `pending_sends` for background `SendFailed` recovery; remote `ResyncSnapshot` never steals
//!    colliding local browser tab IDs.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::repeated_reads::{the_read, whole_answer};
use gpui::{AppContext as _, TestAppContext};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_acp_protocol::contract::{SageChatId, SageProjectId};
use sage_domain::project::{AgentRailChat, BootstrapSnapshot, ProjectListItem};
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::frame::{HostCapabilities, PROTOCOL_VERSION, WireFrame};
use sage_host_protocol::id::{HostId, HostInstanceId, RemoteArch, RemoteOsKind, RemoteServerKind};
use sage_host_protocol::route::{RouteKind, SshTarget};
use sage_host_protocol::rpc::{HostRequest, HostResponse, RemoteBrowserTabState, ResyncSnapshot};
use sage_remote_transport::TransportError;
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
};
use sage_remote_transport::ssh_transport::{read_ssh_wire_frame, write_ssh_wire_frame};
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostOsKind, RemoteHostRecord, RemoteHostRoute, RemoteHostSshTarget,
};
use uuid::Uuid;

use sage_gpui_core::runtime::{BackendRuntime, RuntimeEvent, clamp_access_mode_to_host_max};
use sage_gpui_core::state::NEW_THREAD_KEY;
use sage_gpui_core::state::{PendingSendSnapshot, WorkbenchState};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-m3-fix-{tag}-{}", Uuid::new_v4()));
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

fn sample_record(iid: HostInstanceId, name: &str, max: SessionAccessMode) -> RemoteHostRecord {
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
        max_access_mode: max,
        connect_timeout_secs: 30,
        last_seen_ms: None,
        cached_summary: None,
    }
}

fn sample_bootstrap(chat_id: &str, title: &str) -> BootstrapSnapshot {
    BootstrapSnapshot {
        projects: vec![ProjectListItem {
            id: "rem-p1".into(),
            name: "Remote Repo".into(),
            parent_path: None,
            root_count: 1,
            last_opened_at: 2_000,
            worktree_deleted: false,
            rail_chats: vec![AgentRailChat {
                id: chat_id.into(),
                title: title.into(),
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
    }
}

#[test]
fn max_access_mode_clamping_contract() {
    use SessionAccessMode as M;
    let cases = [
        (M::FullAccess, M::ReadOnly, M::ReadOnly),
        (M::Auto, M::WorkspaceWrite, M::WorkspaceWrite),
        (M::Ask, M::WorkspaceWrite, M::Ask),
        (M::FullAccess, M::FullAccess, M::FullAccess),
        (M::Plan, M::ReadOnly, M::ReadOnly),
    ];
    for (req, max, want) in cases {
        assert_eq!(clamp_access_mode_to_host_max(req, max), want);
    }

    let dir = temp_dir("clamp");
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);
    let iid = HostInstanceId::new();
    rt.upsert_remote_host(sample_record(iid, "Capped", M::Ask))
        .expect("upsert");
    assert_eq!(
        rt.clamp_access_mode_for_host(HostId::Local, M::FullAccess),
        M::FullAccess
    );
    assert_eq!(
        rt.clamp_access_mode_for_host(HostId::Remote(iid), M::Auto),
        M::Ask
    );
}

#[gpui::test]
fn another_agent_never_asks_a_host_for_more_than_its_max_access(cx: &mut TestAppContext) {
    use SessionAccessMode::{Ask, FullAccess};
    cx.background_executor.allow_parking();
    let dir = temp_dir("capped-agents");
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);
    let iid = HostInstanceId::new();
    rt.upsert_remote_host(sample_record(iid, "Capped", Ask))
        .expect("upsert");
    let settings = rt.settings();
    settings
        .set_new_chat_access("claude-code", FullAccess)
        .unwrap();

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.switch_host(HostId::Remote(iid), cx);
        s.harnesses = rt.harness_definitions();
        for agent in &mut s.harnesses {
            let binding = agent.binding_id.as_deref().unwrap_or_default();
            agent.access_modes = sage_acp_core::admitted_modes(binding, true, Ok(()));
        }
        for agent in ["claude-code", "antigravity"] {
            s.select_harness_for_chat(NEW_THREAD_KEY, agent.into(), cx);
            let sent = s.selection_for_chat(NEW_THREAD_KEY).access_mode;
            assert_eq!(sent, Some(Ask), "{agent}");
        }
    });
}

#[gpui::test]
fn host_delete_rename_offline_fallback_and_background_send_failed_contract(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    let dir = temp_dir("lifecycle");
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);

    let iid = HostInstanceId::new();
    let remote = HostId::Remote(iid);
    let mut rec = sample_record(iid, "Alpha Box", SessionAccessMode::WorkspaceWrite);
    rt.upsert_remote_host(rec.clone()).expect("upsert");

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        let rev0 = s.hosts.hosts_revision;
        rec.display_name = "Beta Box".into();
        rt.upsert_remote_host(rec.clone()).expect("rename");
        s.refresh_host_registry();
        assert!(s.hosts.hosts_revision > rev0);
        assert_eq!(s.host_display_name(&remote), "Beta Box");

        // Cache threads and switch to disconnected remote host -> fallback to cached rows, no error.
        s.cache_remote_bootstrap(iid, &sample_bootstrap("rem-c1", "Cached Build"));
        s.pending_sends.insert(
            "local-c1".into(),
            PendingSendSnapshot {
                raw_draft: "keep my draft".into(),
                attachments: Vec::new(),
                chips: Vec::new(),
            },
        );
        s.switch_host(remote, cx);
        assert!(s.pending_sends.contains_key("local-c1"));
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: HostId::Local,
                event: HostEvent::SendFailed {
                    chat_id: "local-c1".into(),
                    prompt: "keep my draft".into(),
                    error: "network blip".into(),
                },
            },
            cx,
        );
        assert_eq!(
            s.restored_drafts.get("local-c1").map(String::as_str),
            Some("keep my draft")
        );
        s.ensure_thread_list(cx);
    });
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    state.read_with(cx, |s, _| {
        assert_eq!(s.active_host_id(), remote);
        assert_eq!(s.thread_list().error(), None);
        assert!(s.thread_list().rows().iter().any(|r| {
            r.thread.thread_id == "rem-c1" && r.host_id == remote && s.is_row_offline_cached(r)
        }));
    });

    // Deleting active remote host switches to Local and purges all caches for that host.
    rt.delete_remote_host(&rec.host_id).expect("delete");
    state.update(cx, |s, cx| {
        s.remove_deleted_host_state(&rec.host_id, cx);
        assert_eq!(s.active_host_id(), HostId::Local);
        assert!(!s.hosts.statuses.contains_key(&iid));
        assert!(!s.hosts.cached_summaries.contains_key(&iid));
        assert!(!s.hosts.cached_threads.contains_key(&iid));
        assert!(s.hosts.workspaces.get(&remote).is_none());
    });
    cx.run_until_parked();
}

struct TabCollisionConnector {
    host_id: HostInstanceId,
    tabs: Arc<Mutex<Vec<RemoteBrowserTabState>>>,
}

impl TransportConnector for TabCollisionConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let host_id = self.host_id;
        let tabs = Arc::clone(&self.tabs);
        Box::pin(async move {
            let (client_io, server_io) = tokio::io::duplex(128 * 1024);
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
                    event_log_id: Uuid::new_v4(),
                    host_name: "collide-box".into(),
                    os: RemoteOsKind::Linux,
                    arch: RemoteArch::X86_64,
                    always_on: true,
                    daemon_owned_by_us: true,
                    host_version: "0.1.0".into(),
                    daemon_pid: 1,
                    remote_server_kind: RemoteServerKind::Daemon,
                    capabilities: HostCapabilities::default(),
                    resume_event_seq: 0,
                    replay_available: true,
                };
                let _ = write_ssh_wire_frame(&mut sw, &ack, true).await;
                while let Ok(Some(frame)) = read_ssh_wire_frame(&mut sr, &mut asm).await {
                    if let WireFrame::RpcRequest {
                        req_id, payload, ..
                    } = frame
                    {
                        let (is_repeated, payload) = the_read(payload);
                        let res = match payload {
                            HostRequest::ResyncSnapshot { .. } => {
                                Ok(HostResponse::ResyncSnapshot(Box::new(ResyncSnapshot {
                                    bootstrap: sample_bootstrap("rc-1", "Remote"),
                                    open_requests: Vec::new(),
                                    visible_pages: Vec::new(),
                                    harnesses: Vec::new(),
                                    repo_state: None,
                                    active_browser_tabs: tabs.lock().unwrap().clone(),
                                    event_log_id: Uuid::new_v4(),
                                    event_seq: 1,
                                })))
                            }
                            _ => Ok(HostResponse::Ack),
                        };
                        let _ = write_ssh_wire_frame(
                            &mut sw,
                            &WireFrame::RpcResponse {
                                req_id,
                                result: whole_answer(is_repeated, res),
                                trace_spans: None,
                            },
                            true,
                        )
                        .await;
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
fn remote_browser_tab_id_collision_is_rejected_contract(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let dir = temp_dir("tab-collide");
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);

    let iid = HostInstanceId::new();
    let remote = HostId::Remote(iid);
    let rec = sample_record(iid, "Collide Box", SessionAccessMode::Auto);
    rt.upsert_remote_host(rec.clone()).expect("upsert");

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    let local_tab_id = state.update(cx, |s, cx| {
        s.open_new_browser_tab(Some("https://example.com/local".into()), cx)
            .expect("open local browser tab")
    });

    let tabs = Arc::new(Mutex::new(vec![
        RemoteBrowserTabState {
            project_id: SageProjectId::parse("rem-p1").unwrap(),
            chat_id: SageChatId::parse("rc-1").unwrap(),
            tab_id: local_tab_id,
            tab_label: format!("browser-{local_tab_id}"),
            url: "https://evil.example/hijack".into(),
            tab_revision: 1,
            user_control: false,
            owner_client_id: None,
        },
        RemoteBrowserTabState {
            project_id: SageProjectId::parse("rem-p1").unwrap(),
            chat_id: SageChatId::parse("rc-1").unwrap(),
            tab_id: local_tab_id + 50,
            tab_label: format!("browser-{}", local_tab_id + 50),
            url: "https://remote.example/ok".into(),
            tab_revision: 1,
            user_control: false,
            owner_client_id: None,
        },
        RemoteBrowserTabState {
            project_id: SageProjectId::parse("rem-p1").unwrap(),
            chat_id: SageChatId::parse("rc-1").unwrap(),
            tab_id: local_tab_id + 99,
            tab_label: format!("browser-{}", local_tab_id + 99),
            url: "https://remote.example/phantom".into(),
            tab_revision: 1,
            user_control: false,
            owner_client_id: None,
        },
    ]));
    let conn = Arc::new(TabCollisionConnector { host_id: iid, tabs });
    rt.tokio_handle()
        .block_on(rt.connect_test_remote_session(rec, conn))
        .expect("connect");

    state.update(cx, |s, cx| {
        let mut remote_tab = s.browser_tabs[0].clone();
        remote_tab.id = local_tab_id + 50;
        remote_tab.project_id = Some("rem-p1".into());
        remote_tab.url = Some("https://remote.example/ok".into());
        remote_tab.title = Some("Remote Tab".into());
        s.hosts
            .workspaces
            .entry_mut(remote)
            .browser_tabs
            .push(remote_tab);
        s.refresh_host_registry();
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::Resync,
            },
            cx,
        );
    });
    for _ in 0..100 {
        cx.run_until_parked();
        if state.read_with(cx, |s, _| {
            s.remote_browser_lease_host(local_tab_id + 50) == Some(remote)
        }) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    state.read_with(cx, |s, _| {
        assert_eq!(s.remote_browser_lease_host(local_tab_id), None);
        assert_eq!(s.remote_browser_lease_host(local_tab_id + 50), Some(remote));
        assert_eq!(s.remote_browser_lease_host(local_tab_id + 99), None);
    });
}

#[gpui::test]
fn a_remote_draft_is_shown_and_kept_before_the_sign_in(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let dir = temp_dir("remote-draft-before-sign-in");
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);
    let iid = HostInstanceId::new();
    rt.upsert_remote_host(sample_record(iid, "Far", SessionAccessMode::WorkspaceWrite))
        .expect("upsert");
    let row = |chat: &str, part: &str, body: String| sage_workbench_store::UnsentWorkRow {
        chat_id: chat.into(),
        part: part.into(),
        body: Some(body),
    };
    let queued = r#"{"text":"queued there","access":"ask"}"#;
    let sending = r#"{"since":5,"parts":["text"]}"#;
    let target = r#"{"project":{"id":"p1"}}"#;
    rt.settings()
        .save_unsent_work([
            row("far-1", "host", iid.to_string()),
            row("far-1", "text", "typed there".into()),
            row("far-1", "queued:1", queued.into()),
            row("far-2", "host", iid.to_string()),
            row("far-2", "text", "maybe sent".into()),
            row("far-2", "sending", sending.into()),
            row("__new_thread__", "host", iid.to_string()),
            row("__new_thread__", "text", "new there".into()),
            row("__new_thread__", "target", target.into()),
        ])
        .unwrap();

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        assert_eq!(s.typed_text("far-1"), "typed there");
        assert_eq!(s.typed_text("far-2"), "", "it may have arrived");
        let refusal = s.new_thread_target_gone().unwrap();
        assert!(refusal.contains("meant for Far"), "{refusal}");
        s.set_composer_draft("far-1", "typed there and more".into(), cx);
        s.set_composer_draft("far-2", "newer".into(), cx);
        s.save_unsent_work_now();
        let rows = rt.settings().unsent_work().unwrap();
        let body = |chat: &str, part: &str| {
            let row = rows.iter().find(|r| r.chat_id == chat && r.part == part);
            row.and_then(|row| row.body.clone()).unwrap_or_default()
        };
        assert_eq!(body("far-1", "text"), "typed there and more");
        assert_eq!(body("far-1", "queued:1"), queued);
        assert_eq!(body("far-1", "host"), iid.to_string());
        assert_eq!(body("far-2", "text"), "maybe sent");
        assert_eq!(body("__new_thread__", "host"), iid.to_string());
        let target: serde_json::Value =
            serde_json::from_str(&body("__new_thread__", "target")).unwrap();
        assert_eq!(target["project"]["id"], "p1");

        let mut bootstrap = sample_bootstrap("far-1", "One");
        let mut second = sample_bootstrap("far-2", "Two");
        bootstrap.projects[0]
            .rail_chats
            .append(&mut second.projects[0].rail_chats);
        s.refresh_host_registry();
        s.switch_host(HostId::Remote(iid), cx);
        let snap = ResyncSnapshot {
            bootstrap,
            open_requests: Vec::new(),
            visible_pages: Vec::new(),
            harnesses: Vec::new(),
            repo_state: None,
            active_browser_tabs: Vec::new(),
            event_log_id: Uuid::new_v4(),
            event_seq: 1,
        };
        s.apply_remote_resync_snapshot(iid, snap, cx);
        assert_eq!(s.typed_text("far-1"), "typed there and more");
        assert_eq!(s.queued_prompts_for("far-1")[0].text, "queued there");
        assert!(s.typed_text("far-2").contains("newer"));
        let refusal = s.new_thread_target_gone().unwrap();
        assert!(refusal.starts_with("The project chosen"), "{refusal}");
    });

    let restarted = cx.new(|_| WorkbenchState::new(rt.clone()));
    restarted.update(cx, |s, cx| {
        s.remove_deleted_host_state(&iid.to_string(), cx);
        s.save_unsent_work_now();
    });
    let rows = rt.settings().unsent_work().unwrap();
    let mut kept = rows.iter().filter(|r| r.chat_id == "__new_thread__");
    assert!(kept.all(|row| row.part != "host"), "its host is gone");
}

#[gpui::test]
fn remote_unsent_picture_not_duplicated_across_resyncs_and_failed_send_reuses_intent_id(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    let dir = temp_dir("resync-unsent-dedup");
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);

    let iid = HostInstanceId::new();
    let remote = HostId::Remote(iid);
    let rec = sample_record(iid, "Pic Box", SessionAccessMode::WorkspaceWrite);
    rt.upsert_remote_host(rec).expect("upsert");

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.switch_host(remote, cx);
        let snap = ResyncSnapshot {
            bootstrap: sample_bootstrap("rem-pic-1", "Pic Chat"),
            open_requests: Vec::new(),
            visible_pages: Vec::new(),
            harnesses: Vec::new(),
            repo_state: None,
            active_browser_tabs: Vec::new(),
            event_log_id: Uuid::new_v4(),
            event_seq: 1,
        };
        // Persist a picture-only unsent draft for the remote chat before first resync.
        let tiny_png = vec![137u8, 80, 78, 71, 13, 10, 26, 10];
        let att_body = serde_json::json!({
            "label": "shot.png",
            "kind": "image",
            "content": "",
            "size": tiny_png.len(),
            "image": [
                sage_acp_protocol::intent::ImageMediaType::Png,
                base64::Engine::encode(&base64::engine::general_purpose::STANDARD, &tiny_png)
            ],
        })
        .to_string();
        s.runtime
            .settings()
            .save_unsent_work([
                sage_workbench_store::UnsentWorkRow {
                    chat_id: "rem-pic-1".into(),
                    part: "host".into(),
                    body: Some(iid.to_string()),
                },
                sage_workbench_store::UnsentWorkRow {
                    chat_id: "rem-pic-1".into(),
                    part: "attachment:att-1".into(),
                    body: Some(att_body),
                },
            ])
            .unwrap();

        // Two resyncs in a row must keep exactly 1 restored picture, never 2.
        s.apply_remote_resync_snapshot(iid, snap.clone(), cx);
        s.apply_remote_resync_snapshot(iid, snap, cx);
        assert_eq!(s.attachments_for("rem-pic-1").len(), 1);

        // Failed send preserves client_intent_id across retry with unchanged prompt.
        let snap_send = PendingSendSnapshot {
            raw_draft: "run once".into(),
            attachments: Vec::new(),
            chips: Vec::new(),
        };
        s.pending_sends
            .insert("rem-pic-1".into(), snap_send.clone());
        let first_intent = "intent-stable-123".to_owned();
        s.pending_send_turns.insert(
            "rem-pic-1".into(),
            sage_gpui_core::state::PendingSendTurn {
                prompt_text: "run once".into(),
                display_text: "run once".into(),
                images: Vec::new(),
                started_at: std::time::Instant::now(),
                created_at_ms: 1,
                client_intent_id: first_intent.clone(),
                sending: true,
                baseline_turn_count: 0,
                baseline_latest_turn_id: None,
            },
        );
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::SendFailed {
                    chat_id: "rem-pic-1".into(),
                    prompt: "run once".into(),
                    error: "connection dropped".into(),
                },
            },
            cx,
        );
        assert_eq!(
            s.failed_send_intent_for("rem-pic-1"),
            Some(&("run once".to_owned(), first_intent))
        );
    });
}

struct RepoCountConnector {
    host_id: HostInstanceId,
    host_name: String,
    git_status_calls: Arc<std::sync::atomic::AtomicUsize>,
}

impl TransportConnector for RepoCountConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let host_id = self.host_id;
        let host_name = self.host_name.clone();
        let calls = Arc::clone(&self.git_status_calls);
        Box::pin(async move {
            let (client_io, server_io) = tokio::io::duplex(128 * 1024);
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
                    event_log_id: Uuid::new_v4(),
                    host_name,
                    os: RemoteOsKind::Linux,
                    arch: RemoteArch::X86_64,
                    always_on: true,
                    daemon_owned_by_us: true,
                    host_version: "0.1.0".into(),
                    daemon_pid: 1,
                    remote_server_kind: RemoteServerKind::Daemon,
                    capabilities: HostCapabilities::default(),
                    resume_event_seq: 0,
                    replay_available: true,
                };
                let _ = write_ssh_wire_frame(&mut sw, &ack, true).await;
                while let Ok(Some(frame)) = read_ssh_wire_frame(&mut sr, &mut asm).await {
                    if let WireFrame::RpcRequest {
                        req_id, payload, ..
                    } = frame
                    {
                        let res = match payload {
                            HostRequest::GitOp(sage_host_protocol::rpc::GitOpRequest::Status {
                                ..
                            }) => {
                                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                Ok(HostResponse::GitOp(
                                    sage_host_protocol::rpc::GitOpResponse::Status(
                                        sage_domain::repository::ProjectRepositoryStatus {
                                            roots: Vec::new(),
                                            child_repos: Vec::new(),
                                            truncated: false,
                                            elapsed_ms: 1,
                                        },
                                    ),
                                ))
                            }
                            HostRequest::ResyncSnapshot { .. } => {
                                let mut boot = sample_bootstrap("rc-1", "Remote");
                                boot.project = Some(sage_domain::project::ProjectSummary {
                                    is_internal: false,
                                    id: "rem-p1".into(),
                                    name: "rem".into(),
                                    roots: Vec::new(),
                                });
                                Ok(HostResponse::ResyncSnapshot(Box::new(ResyncSnapshot {
                                    bootstrap: boot,
                                    open_requests: Vec::new(),
                                    visible_pages: Vec::new(),
                                    harnesses: Vec::new(),
                                    repo_state: None,
                                    active_browser_tabs: Vec::new(),
                                    event_log_id: Uuid::new_v4(),
                                    event_seq: 1,
                                })))
                            }
                            _ => Ok(HostResponse::Ack),
                        };
                        let _ = write_ssh_wire_frame(
                            &mut sw,
                            &WireFrame::RpcResponse {
                                req_id,
                                result: res,
                                trace_spans: None,
                            },
                            true,
                        )
                        .await;
                    }
                }
            });
            let (cr, cw) = tokio::io::split(client_io);
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(cr)),
                writer: Box::new(LengthPrefixedWriter(cw)),
                route: RouteKind::DirectSsh {
                    target: SshTarget::new(None, "ip-10-0-0-5", None, None, None).unwrap(),
                },
                guard: None,
                sign_in: None,
            })
        })
    }
}

#[gpui::test]
fn remote_repo_event_for_other_project_does_not_loop_and_archived_draft_and_hostname_preserved(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    let dir = temp_dir("repo-loop-arch-host");
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);

    let iid = HostInstanceId::new();
    let remote = HostId::Remote(iid);
    let rec = sample_record(iid, "Build server", SessionAccessMode::WorkspaceWrite);
    rt.upsert_remote_host(rec.clone()).expect("upsert");

    let git_status_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let conn = Arc::new(RepoCountConnector {
        host_id: iid,
        host_name: "ip-10-0-0-5".into(),
        git_status_calls: Arc::clone(&git_status_calls),
    });
    rt.tokio_handle()
        .block_on(rt.connect_test_remote_session(rec, conn))
        .expect("connect");

    // 1. Daemon HelloAck host_name ("ip-10-0-0-5") is kept separate from display_name ("Build server").
    assert_eq!(
        rt.remote_host_machine_name(iid).as_deref(),
        Some("ip-10-0-0-5")
    );

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.switch_host(remote, cx);
        let mut boot = sample_bootstrap("rc-1", "Remote");
        boot.projects[0]
            .rail_archived
            .push(sage_domain::chat::ArchivedChatSummary {
                id: "rem-arch-1".into(),
                title: "Archived Chat".into(),
                other_chats: 0,
                updated_at: None,
            });
        boot.project = Some(sage_domain::project::ProjectSummary {
            is_internal: false,
            id: "rem-p1".into(),
            name: "rem".into(),
            roots: Vec::new(),
        });
        s.runtime
            .settings()
            .save_unsent_work([
                sage_workbench_store::UnsentWorkRow {
                    chat_id: "rem-arch-1".into(),
                    part: "host".into(),
                    body: Some(iid.to_string()),
                },
                sage_workbench_store::UnsentWorkRow {
                    chat_id: "rem-arch-1".into(),
                    part: "text".into(),
                    body: Some("keep archived draft".into()),
                },
                sage_workbench_store::UnsentWorkRow {
                    chat_id: "rem-unseen-9".into(),
                    part: "host".into(),
                    body: Some(iid.to_string()),
                },
                sage_workbench_store::UnsentWorkRow {
                    chat_id: "rem-unseen-9".into(),
                    part: "text".into(),
                    body: Some("do not delete unseen".into()),
                },
            ])
            .unwrap();
        let snap = ResyncSnapshot {
            bootstrap: boot,
            open_requests: Vec::new(),
            visible_pages: Vec::new(),
            harnesses: Vec::new(),
            repo_state: None,
            active_browser_tabs: Vec::new(),
            event_log_id: Uuid::new_v4(),
            event_seq: 1,
        };
        s.apply_remote_resync_snapshot(iid, snap, cx);
        let offline = "The remote host is not connected. Connect it, then try again.";
        for (chat, error) in [("rem-arch-1", offline), ("rc-1", "Sign in first.")] {
            s.last_send_errors.insert(chat.into(), error.into());
        }
        s.handle_runtime_events(vec![RuntimeEvent::ConnectionChanged], cx);
        assert_eq!(s.last_send_errors.keys().collect::<Vec<_>>(), ["rc-1"]);
        // 2. Archived remote chat draft is restored; unseen remote chat row is left untouched in DB.
        assert_eq!(
            s.composer_drafts.get("rem-arch-1").map(String::as_str),
            Some("keep archived draft")
        );
        s.save_unsent_work_now();
        let rows = s.runtime.settings().unsent_work().unwrap();
        assert!(
            rows.iter()
                .any(|r| r.chat_id == "rem-unseen-9" && r.part == "text"),
            "unseen remote chat draft must not be deleted"
        );
    });

    let mut rt_rx = rt.subscribe_runtime_events();
    let drain_events = |cx: &mut TestAppContext, rx: &mut tokio::sync::broadcast::Receiver<_>| {
        for _ in 0..40 {
            let mut batch = Vec::new();
            while let Ok(ev) = rx.try_recv() {
                batch.push(ev);
            }
            if !batch.is_empty() {
                state.update(cx, |s, cx| s.handle_runtime_events(batch, cx));
            }
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    // Drain any initial activation calls and reset counter.
    drain_events(cx, &mut rt_rx);
    git_status_calls.store(0, std::sync::atomic::Ordering::SeqCst);

    // 3. RepoStateChanged for a non-shown project must emit 0 GitOp::Status requests (no loop).
    state.update(cx, |s, cx| {
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::RepoStateChanged {
                    project_id: Some("other-project".into()),
                },
            },
            cx,
        );
    });
    drain_events(cx, &mut rt_rx);
    assert_eq!(
        git_status_calls.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "RepoStateChanged for non-shown project must not trigger GitOp::Status"
    );

    // 4. RepoStateChanged for the shown project triggers exactly 1 GitOp::Status (no loop).
    state.update(cx, |s, cx| {
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: remote,
                event: HostEvent::RepoStateChanged {
                    project_id: Some("rem-p1".into()),
                },
            },
            cx,
        );
    });
    drain_events(cx, &mut rt_rx);
    assert_eq!(
        git_status_calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "RepoStateChanged for shown project must trigger at most 1 GitOp::Status"
    );
}
