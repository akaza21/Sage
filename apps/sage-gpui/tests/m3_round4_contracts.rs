//! Lean black-box regression contracts for PR #1168 Round-4 real-app fixes.
//!
//! Contracts locked in:
//! 1. `RemoteHostSession::call` succeeds from GPUI `cx.spawn` (non-Tokio executor) without panic.
//! 2. Remote project browse, list, open, save, search, diff, stage, and commit run on the remote daemon;
//!    unsupported remote Git ops return a plain-language error instead of local engine errors.
//! 3. `apply_remote_resync_snapshot` marks `open_requests.loaded`, refreshes missing Git status,
//!    triggers daemon harness discovery, `prompt_open_project_folder` opens `RemoteFolderPicker`,
//!    and `mark_host_connecting` + `friendly_connect_error` provide immediate plain-language UX.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AppContext as _, TestAppContext};
use sage_acp_protocol::access_mode::SessionAccessMode;
use sage_domain::editor::{BufferSnapshotRequest, TextEncoding};
use sage_domain::resource::ResourceRef;
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::event::{HostEvent, HostEventEnvelope};
use sage_host_protocol::frame::{HostCapabilities, PROTOCOL_VERSION, WireFrame};
use sage_host_protocol::id::{
    HostId, HostInstanceId, RemoteArch, RemoteOsKind, RemotePath, RemoteServerKind,
};
use sage_host_protocol::route::{HostConnectionState, RouteKind, SshTarget};
use sage_host_protocol::rpc::{HostRequest, HostResponse, ResyncSnapshot};
use sage_host_runtime::{HostBackend as _, HostRunMode, LocalHostEngine};
use sage_remote_transport::TransportError;
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_remote_transport::session_wire::{
    BoxFuture, LengthPrefixedReader, LengthPrefixedWriter, TransportConnector, WireTransportStream,
};
use sage_remote_transport::ssh_transport::{read_ssh_wire_frame, write_ssh_wire_frame};
use sage_workbench_store::{
    IdleShutdownPolicy, RemoteHostOsKind, RemoteHostRecord, RemoteHostRoute, RemoteHostSshTarget,
};
use sage_workspace::search::{SearchControl, WorkspaceSearchOptions};
use uuid::Uuid;

use sage_gpui::runtime::{BackendRuntime, friendly_connect_error};
use sage_gpui::state::{ActiveOverlay, WorkbenchState, prompt_open_project_folder};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sage-r4-{tag}-{}", Uuid::new_v4()));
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

struct EngineGuard(Arc<LocalHostEngine>, PathBuf);
impl Drop for EngineGuard {
    fn drop(&mut self) {
        self.0.shutdown_blocking();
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
                host: "ubuntu-box".into(),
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
        max_access_mode: SessionAccessMode::Auto,
        connect_timeout_secs: 15,
        last_seen_ms: None,
        cached_summary: None,
    }
}

/// Real in-memory duplex bridge to an actual `LocalHostEngine` acting as a remote daemon.
struct RealEngineConnector {
    engine: Arc<LocalHostEngine>,
    host_name: String,
}

impl TransportConnector for RealEngineConnector {
    fn connect(&self) -> BoxFuture<'_, Result<WireTransportStream, TransportError>> {
        let engine = Arc::clone(&self.engine);
        let host_name = self.host_name.clone();
        Box::pin(async move {
            let (client_io, server_io) = tokio::io::duplex(256 * 1024);
            let (client_read, client_write) = tokio::io::split(client_io);
            let (mut srv_read, mut srv_write) = tokio::io::split(server_io);
            tokio::spawn(async move {
                let mut asm = FramePartAssembler::default();
                let mut client_id = String::from("test-client");
                while let Ok(Some(frame)) = read_ssh_wire_frame(&mut srv_read, &mut asm).await {
                    match frame {
                        WireFrame::Hello { client_id: cid, .. } => {
                            client_id = cid;
                            let ack = WireFrame::HelloAck {
                                protocol_version: PROTOCOL_VERSION,
                                host_id: engine.host_instance_id(),
                                event_log_id: engine.event_log_id(),
                                host_name: host_name.clone(),
                                os: RemoteOsKind::Linux,
                                arch: RemoteArch::X86_64,
                                always_on: true,
                                daemon_owned_by_us: true,
                                host_version: env!("CARGO_PKG_VERSION").into(),
                                daemon_pid: std::process::id(),
                                remote_server_kind: RemoteServerKind::Daemon,
                                capabilities: HostCapabilities::default(),
                                resume_event_seq: engine.event_seq(),
                                replay_available: true,
                            };
                            if write_ssh_wire_frame(&mut srv_write, &ack, true)
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        WireFrame::Ping { nonce } => {
                            let _ = write_ssh_wire_frame(
                                &mut srv_write,
                                &WireFrame::Pong { nonce },
                                true,
                            )
                            .await;
                        }
                        WireFrame::RpcRequest {
                            req_id, payload, ..
                        } => {
                            let res = engine.dispatch(&client_id, payload).await;
                            let reply = WireFrame::RpcResponse {
                                req_id,
                                result: res,
                            };
                            if write_ssh_wire_frame(&mut srv_write, &reply, true)
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            });
            Ok(WireTransportStream {
                reader: Box::new(LengthPrefixedReader(client_read)),
                writer: Box::new(LengthPrefixedWriter(client_write)),
                route: RouteKind::DirectSsh {
                    target: SshTarget::new(Some("dev".into()), "ubuntu-box", Some(22), None, None)
                        .unwrap(),
                },
                guard: None,
            })
        })
    }
}

fn run_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap_or_else(|e| panic!("git {args:?}: {e}"));
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[gpui::test]
fn gpui_cx_spawn_session_call_does_not_panic_without_tokio_reactor(cx: &mut TestAppContext) {
    cx.background_executor.allow_parking();
    let local_dir = temp_dir("cxspawn-local");
    let remote_dir = temp_dir("cxspawn-remote");
    let local_rt = BackendRuntime::open_in(local_dir.clone()).expect("open local");
    let _local_guard = RuntimeGuard(local_rt.clone(), local_dir);
    let remote_engine = Arc::new(
        LocalHostEngine::open_in(
            remote_dir.clone(),
            HostRunMode::Daemon {
                idle_exit_secs: 0,
                started_by_us: true,
                server_kind: RemoteServerKind::Daemon,
            },
        )
        .expect("open remote daemon"),
    );
    let _remote_guard = EngineGuard(Arc::clone(&remote_engine), remote_dir);

    let iid = remote_engine.host_instance_id();
    let conn = Arc::new(RealEngineConnector {
        engine: Arc::clone(&remote_engine),
        host_name: "ubuntu-dev".into(),
    });
    let session = local_rt
        .tokio_handle()
        .block_on(RemoteHostSession::connect_once(
            conn,
            SessionConfig {
                client_id: "gpui-cx-spawn-test".into(),
                client_version: env!("CARGO_PKG_VERSION").into(),
                expected_host_id: Some(iid),
                auth_proof: None,
                ping_cohort: None,
            },
        ))
        .expect("connect session");

    // Calling `session.call` directly inside GPUI `cx.spawn` (NO Tokio reactor on this thread)
    // must succeed without panicking (`RC 5062632705`).
    let outcome = Arc::new(std::sync::Mutex::new(None));
    let out_slot = Arc::clone(&outcome);
    cx.spawn({
        let session = Arc::clone(&session);
        async move |_| {
            let res = session
                .call("gpui-cx-spawn-test", HostRequest::HostStatus)
                .await;
            *out_slot.lock().unwrap() = Some(res);
        }
    })
    .detach();
    for _ in 0..50 {
        cx.run_until_parked();
        if outcome.lock().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let resp = outcome
        .lock()
        .unwrap()
        .take()
        .expect("HostStatus task must complete from cx.spawn")
        .expect("HostStatus must succeed from cx.spawn");
    assert!(matches!(resp, HostResponse::HostStatus(st) if st.host_id == iid));
    session.shutdown();
}

#[test]
fn remote_daemon_folder_browse_workspace_crud_search_diff_and_commit_contract() {
    let local_dir = temp_dir("e2e-local");
    let remote_dir = temp_dir("e2e-remote");
    let repo_parent = temp_dir("e2e-repos");
    let repo_dir = repo_parent.join("demo-repo");
    fs::create_dir_all(&repo_dir).expect("create repo dir");
    fs::write(repo_dir.join("hello.txt"), "alpha line\n").expect("write hello.txt");
    run_git(&repo_dir, &["init"]);
    run_git(&repo_dir, &["config", "user.email", "sage@example.com"]);
    run_git(&repo_dir, &["config", "user.name", "Sage Test"]);
    run_git(&repo_dir, &["add", "hello.txt"]);
    run_git(&repo_dir, &["commit", "-m", "initial commit"]);

    let local_rt = BackendRuntime::open_in(local_dir.clone()).expect("open local");
    let _local_guard = RuntimeGuard(local_rt.clone(), local_dir);
    let remote_engine = Arc::new(
        LocalHostEngine::open_in(
            remote_dir.clone(),
            HostRunMode::Daemon {
                idle_exit_secs: 0,
                started_by_us: true,
                server_kind: RemoteServerKind::Daemon,
            },
        )
        .expect("open remote daemon"),
    );
    let _remote_guard = EngineGuard(Arc::clone(&remote_engine), remote_dir);

    let iid = remote_engine.host_instance_id();
    let remote = HostId::Remote(iid);
    let rec = sample_record(iid, "Ubuntu Box");
    local_rt.upsert_remote_host(rec.clone()).expect("upsert");
    let conn = Arc::new(RealEngineConnector {
        engine: Arc::clone(&remote_engine),
        host_name: "ubuntu-box".into(),
    });
    local_rt
        .tokio_handle()
        .block_on(local_rt.connect_test_remote_session(rec, conn))
        .expect("connect");

    // 1. Remote directory browsing (`RC 5062632714`).
    let parent_rp = RemotePath::new(repo_parent.to_string_lossy().into_owned()).unwrap();
    let (cur, _parent, dirs) = local_rt
        .tokio_handle()
        .block_on(local_rt.list_remote_dirs_on_host(remote, Some(parent_rp)))
        .expect("list_remote_dirs_on_host");
    assert!(!cur.as_str().is_empty());
    assert!(
        dirs.iter().any(|d| d.name == "demo-repo"),
        "expected demo-repo in {dirs:?}"
    );

    // 2. Create remote project -> host_for_project resolves to Remote(iid).
    let repo_rp = RemotePath::new(repo_dir.to_string_lossy().into_owned()).unwrap();
    let boot = local_rt
        .create_project_for_host(remote, repo_rp)
        .expect("create remote project");
    let project = boot.project.expect("active project");
    let pid = project.id.clone();
    let root_id = project.roots[0].id.clone();
    assert_eq!(local_rt.host_for_project(&pid), remote);

    // 3. List remote directory (`RC 5062632717`).
    let listing = local_rt
        .list_directory(&pid, &root_id, "")
        .expect("remote list_directory");
    assert!(listing.entries.iter().any(|e| e.name == "hello.txt"));

    // 4. Open & save remote editor document.
    let res = ResourceRef {
        root_id: root_id.clone(),
        relative_path: "hello.txt".into(),
    };
    let doc = local_rt
        .open_editor_document(&pid, &res)
        .expect("remote open_editor_document");
    assert_eq!(doc.buffer.content, "alpha line\n");
    let saved = local_rt
        .save_editor_document(
            &pid,
            BufferSnapshotRequest {
                resource: res.clone(),
                base: doc.base,
                line_ending: doc.line_ending,
                encoding: TextEncoding::default(),
                content: "alpha line\nbeta needle\n".into(),
                revision: 1,
            },
        )
        .expect("remote save_editor_document");
    assert_eq!(saved.outcome, "saved");
    assert_eq!(
        fs::read_to_string(repo_dir.join("hello.txt")).unwrap(),
        "alpha line\nbeta needle\n"
    );

    // 5. Search remote workspace.
    let (hits, _trunc) = local_rt
        .search_workspace(
            &pid,
            "beta needle",
            &WorkspaceSearchOptions::default(),
            &SearchControl::default(),
        )
        .expect("remote search_workspace");
    assert!(
        hits.iter()
            .any(|h| h.resource.relative_path == "hello.txt" && h.preview.contains("beta needle")),
        "expected remote search hit, got {hits:?}"
    );

    // 6. Remote Git status, diff, stage, and commit.
    let status = local_rt
        .tokio_handle()
        .block_on(local_rt.fetch_remote_repo_status(remote, &pid))
        .expect("remote git status");
    assert!(status.roots.iter().any(|r| r.state == "repository"));

    let diff = local_rt
        .git_file_diff(&pid, &res)
        .expect("remote git_file_diff");
    assert!(
        diff.hunks
            .iter()
            .flat_map(|h| &h.lines)
            .any(|l| l.text.contains("beta needle")),
        "expected diff to include beta needle"
    );
    local_rt.git_stage(&pid, &res).expect("remote git_stage");
    local_rt
        .git_commit(&pid, &root_id, "remote commit test")
        .expect("remote git_commit");
    assert_eq!(
        run_git(&repo_dir, &["log", "-1", "--pretty=%s"]),
        "remote commit test"
    );

    // 7. Unsupported remote Git op returns a plain-language message, never "root does not belong to project".
    let err = local_rt
        .commit_graph(&pid, &root_id, None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("not available for remote projects"),
        "unexpected error: {err}"
    );

    // 8. Daemon harness discovery runs automatically on startup (no harness stuck in "detecting").
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        if !remote_engine
            .harness_definitions()
            .iter()
            .any(|h| h.install_state == "detecting")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        !remote_engine
            .harness_definitions()
            .iter()
            .any(|h| h.install_state == "detecting"),
        "daemon must finish startup harness discovery"
    );

    let _ = fs::remove_dir_all(&repo_parent);
}

#[gpui::test]
fn round4_ux_states_open_requests_loaded_remote_picker_connecting_and_local_rail_dirty(
    cx: &mut TestAppContext,
) {
    cx.background_executor.allow_parking();
    let dir = temp_dir("ux");
    let rt = BackendRuntime::open_in(dir.clone()).expect("open runtime");
    let _guard = RuntimeGuard(rt.clone(), dir);

    let iid = HostInstanceId::new();
    let remote = HostId::Remote(iid);
    let rec = sample_record(iid, "Offline Box");
    rt.upsert_remote_host(rec.clone()).expect("upsert");

    // 1. Connecting state + friendly error message (`RC 5062632749`).
    rt.mark_host_connecting(&rec.host_id);
    assert!(matches!(
        rt.host_connection_state(&rec.host_id),
        HostConnectionState::Connecting { .. }
    ));
    let friendly = friendly_connect_error("Offline Box", "transport error: operation timed out");
    assert!(
        friendly.contains("Could not reach Offline Box") && friendly.contains("try again"),
        "unexpected friendly error: {friendly}"
    );

    let state = cx.new(|_| WorkbenchState::new(rt.clone()));
    state.update(cx, |s, cx| {
        s.refresh_host_registry();
        s.switch_host(remote, cx);
        // 2. Empty remote resync marks `open_requests.loaded = true` (`RC 5062632722`).
        s.apply_remote_resync_snapshot(
            iid,
            ResyncSnapshot {
                bootstrap: Default::default(),
                open_requests: Vec::new(),
                visible_pages: Vec::new(),
                harnesses: Vec::new(),
                repo_state: None,
                active_browser_tabs: Vec::new(),
                event_log_id: Uuid::new_v4(),
                event_seq: 1,
            },
            cx,
        );
        assert!(
            s.open_requests.is_loaded(),
            "Now must exit Checking your threads after remote resync"
        );
        // 3. Background local ProjectionChanged marks local workspace rail_dirty (`RC 5062632718`).
        s.handle_host_event_envelope(
            HostEventEnvelope {
                host_id: HostId::Local,
                event: HostEvent::ProjectionChanged {
                    project_id: "p1".into(),
                    chat_id: "c1".into(),
                },
            },
            cx,
        );
    });
    cx.run_until_parked();
    state.read_with(cx, |s, _| {
        assert!(
            s.hosts
                .workspaces
                .get(&HostId::Local)
                .is_some_and(|w| w.rail_dirty),
            "local workspace must remain rail_dirty after background refresh"
        );
    });

    // 4. `prompt_open_project_folder` on remote host opens `RemoteFolderPicker` (`RC 5062632714`).
    cx.update(|cx| prompt_open_project_folder(state.clone(), cx));
    state.read_with(cx, |s, _| {
        assert_eq!(s.overlay, Some(ActiveOverlay::RemoteFolderPicker));
    });
}
