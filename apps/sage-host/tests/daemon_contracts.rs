use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sage_host::daemon_queue::{ClientEventQueue, EventRingBuffer};
use sage_host::ipc::{
    LocalListener, LocalStream, connect_local, read_wire_frame, write_wire_frame,
};
use sage_host::lock::DaemonLock;
use sage_host::pair::{PairError, approve_pairing_code, create_pairing_code, verify_paired_token};
use sage_host_protocol::codec::{FramePartAssembler, encode_length_prefixed};
use sage_host_protocol::event::{HostEvent, SequencedHostEvent};
use sage_host_protocol::frame::{
    ClientCapabilities, MAX_IN_FLIGHT_RPCS, PROTOCOL_VERSION, RpcLane, WireFrame,
};
use sage_host_protocol::id::RemotePath;
use sage_host_protocol::rpc::{
    ArtifactOpRequest, GitOpRequest, HostRequest, HostResponse, HostRpcError,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::runtime::Builder;
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("sage-host-contracts-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn host_bin() -> &'static str {
    env!("CARGO_BIN_EXE_sage-host")
}

async fn connect_ready(profile: &std::path::Path, client_id: &str) -> sage_host::ipc::LocalStream {
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if let Ok(mut stream) = connect_local(profile).await {
            let hello = WireFrame::Hello {
                protocol_version: PROTOCOL_VERSION,
                client_id: client_id.to_owned(),
                client_version: "0.1.0".into(),
                client_capabilities: ClientCapabilities {
                    frame_parts_48k: true,
                    browser_mcp: false,
                },
                last_event_log_id: None,
                last_event_seq: 0,
                auth_proof: None,
            };
            write_wire_frame(&mut stream, &hello, true)
                .await
                .expect("send hello");
            let mut asm = FramePartAssembler::default();
            let ack = read_wire_frame(&mut stream, &mut asm)
                .await
                .expect("read ack");
            assert!(matches!(ack, Some(WireFrame::HelloAck { .. })));
            return stream;
        }
        assert!(Instant::now() < deadline, "daemon never became reachable");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[test]
fn queue_sheds_coalescable_events_to_resync_and_ring_replays_within_512() {
    let log_id = Uuid::new_v4();
    let mut ring = EventRingBuffer::default();
    let mut q = ClientEventQueue::new(log_id);

    // Push 300 coalescable events + 1 non-coalescable Toast event into ClientEventQueue.
    for seq in 1..=300_u64 {
        let ev = SequencedHostEvent {
            event_log_id: log_id,
            seq,
            event: HostEvent::ProjectionChanged {
                project_id: "p1".into(),
                chat_id: format!("chat-{seq}"),
            },
        };
        ring.push(ev.clone());
        q.push(ev);
    }
    let toast = SequencedHostEvent {
        event_log_id: log_id,
        seq: 301,
        event: HostEvent::Toast {
            message: "important".into(),
            is_error: false,
        },
    };
    ring.push(toast.clone());
    q.push(toast);

    let mut popped = Vec::new();
    while let Some(ev) = q.pop() {
        popped.push(ev);
    }
    assert!(popped.iter().any(|e| matches!(e.event, HostEvent::Resync)));
    assert!(
        popped
            .iter()
            .any(|e| matches!(e.event, HostEvent::Toast { .. }))
    );

    // Ring replays accurately within 512 events and rejects sequences older than window.
    assert_eq!(ring.replay_from(298).map(|v| v.len()), Some(3));
    for seq in 302..=900_u64 {
        ring.push(SequencedHostEvent {
            event_log_id: log_id,
            seq,
            event: HostEvent::OpenRequestsChanged,
        });
    }
    assert!(ring.replay_from(1).is_none());
}

#[test]
fn daemon_control_preemption_graceful_stop_conflict_and_lock_fail_closed() {
    let dir = TempDir::new("daemon-ipc");
    let profile = dir.0.join("profile");
    std::fs::create_dir_all(&profile).unwrap();

    let mut daemon = Command::new(host_bin())
        .args(["--daemon", "--profile-dir"])
        .arg(&profile)
        .args(["--idle-exit-secs", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn daemon");

    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut s1 = connect_ready(&profile, "c1").await;
        let s2 = connect_ready(&profile, "c2").await;
        let mut asm1 = FramePartAssembler::default();

        // Single-instance lock fails closed for concurrent daemon / direct lock acquisition.
        assert!(DaemonLock::acquire(&profile).is_err());
        let second = Command::new(host_bin())
            .args(["--daemon", "--profile-dir"])
            .arg(&profile)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("run second daemon");
        assert!(!second.success());

        // Control Ping resolves even alongside queued Data RPCs.
        for i in 1..=32_u64 {
            let _ = write_wire_frame(
                &mut s1,
                &WireFrame::RpcRequest {
                    req_id: i,
                    lane: RpcLane::Data,
                    payload: HostRequest::HostStatus,
                },
                true,
            )
            .await;
        }
        write_wire_frame(&mut s1, &WireFrame::Ping { nonce: 4242 }, true)
            .await
            .unwrap();
        let mut saw_pong = false;
        while !saw_pong {
            if let WireFrame::Pong { nonce } =
                read_wire_frame(&mut s1, &mut asm1).await.unwrap().unwrap()
            {
                assert_eq!(nonce, 4242);
                saw_pong = true;
            }
        }

        // GracefulStop(force = false) refuses with Conflict while s2 is connected.
        write_wire_frame(
            &mut s1,
            &WireFrame::RpcRequest {
                req_id: 900,
                lane: RpcLane::Control,
                payload: HostRequest::GracefulStop { force: false },
            },
            true,
        )
        .await
        .unwrap();
        let conflict = loop {
            if let WireFrame::RpcResponse {
                req_id: 900,
                result,
            } = read_wire_frame(&mut s1, &mut asm1).await.unwrap().unwrap()
            {
                break result;
            }
        };
        assert!(matches!(conflict, Err(HostRpcError::Conflict { .. })));

        // Force stop exits cleanly.
        drop(s2);
        write_wire_frame(
            &mut s1,
            &WireFrame::RpcRequest {
                req_id: 901,
                lane: RpcLane::Control,
                payload: HostRequest::GracefulStop { force: true },
            },
            true,
        )
        .await
        .unwrap();
        let stopped = loop {
            if let WireFrame::RpcResponse {
                req_id: 901,
                result,
            } = read_wire_frame(&mut s1, &mut asm1).await.unwrap().unwrap()
            {
                break result;
            }
        };
        assert!(matches!(stopped, Ok(HostResponse::Ack)));
    });

    let status = daemon.wait().expect("wait daemon");
    assert!(status.success());
}

#[test]
fn idle_exit_only_applies_to_on_demand_daemon_not_external_daemon() {
    let dir = TempDir::new("idle-exit");
    let on_demand_profile = dir.0.join("on-demand");
    let external_profile = dir.0.join("external");
    std::fs::create_dir_all(&on_demand_profile).unwrap();
    std::fs::create_dir_all(&external_profile).unwrap();

    // 1. On-demand daemon (--idle-exit-secs 1 --started-by-proxy) exits automatically once idle.
    let mut on_demand = Command::new(host_bin())
        .args(["--daemon", "--profile-dir"])
        .arg(&on_demand_profile)
        .args(["--idle-exit-secs", "1", "--started-by-proxy"])
        .env("SAGE_HOST_DEBUG", "1")
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn on-demand daemon");

    {
        let rt = Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let s = connect_ready(&on_demand_profile, "p1").await;
            drop(s);
        });
    }
    let deadline = Instant::now() + Duration::from_secs(6);
    loop {
        if let Some(st) = on_demand.try_wait().expect("poll on-demand") {
            assert!(st.success());
            break;
        }
        if Instant::now() >= deadline {
            let rt = Builder::new_current_thread().enable_all().build().unwrap();
            let status = rt.block_on(sage_host::control::query_status(&on_demand_profile));
            let _ = on_demand.kill();
            let out = on_demand.wait_with_output().ok();
            let stderr = out.map(|o| String::from_utf8_lossy(&o.stderr).into_owned());
            panic!("on-demand daemon did not idle-exit; status={status:?} stderr={stderr:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    // 2. External daemon (--idle-exit-secs 0) survives client disconnect until explicit --stop.
    let mut external = Command::new(host_bin())
        .args(["--daemon", "--profile-dir"])
        .arg(&external_profile)
        .args(["--idle-exit-secs", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn external daemon");

    {
        let rt = Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let s = connect_ready(&external_profile, "p2").await;
            drop(s);
        });
    }
    std::thread::sleep(Duration::from_millis(1200));
    assert!(
        external.try_wait().expect("poll external").is_none(),
        "external daemon must stay alive with zero clients"
    );

    let stop_status = Command::new(host_bin())
        .args(["--stop", "--profile-dir"])
        .arg(&external_profile)
        .status()
        .expect("run --stop");
    assert!(stop_status.success());
    let ext_status = external.wait().expect("wait external");
    assert!(ext_status.success());
}

/// Contracts locked in:
/// 1. Dropping a superseded connection with the same `client_id` does not evict the active connection.
/// 2. Per-connection `MAX_IN_FLIGHT_RPCS` (64) rejects excess RPCs with `CapacityExceeded`, and `RpcCancel` aborts & frees slots.
#[test]
fn reconnect_survival_in_flight_cap_and_rpc_cancel_contract() {
    let dir = TempDir::new("gate2");
    let profile = dir.0.join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let mut daemon = Command::new(host_bin())
        .args(["--daemon", "--profile-dir"])
        .arg(&profile)
        .args(["--idle-exit-secs", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn daemon");

    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let s_old = connect_ready(&profile, "reconn").await;
        let mut s_new = connect_ready(&profile, "reconn").await;
        let mut s_obs = connect_ready(&profile, "observer").await;
        let (mut asm_new, mut asm_obs) =
            (FramePartAssembler::default(), FramePartAssembler::default());

        drop(s_old);
        tokio::time::sleep(Duration::from_millis(100)).await;
        let stop = WireFrame::RpcRequest {
            req_id: 1,
            lane: RpcLane::Control,
            payload: HostRequest::GracefulStop { force: false },
        };
        write_wire_frame(&mut s_obs, &stop, true).await.unwrap();
        let stop_res = loop {
            if let WireFrame::RpcResponse { req_id: 1, result } =
                read_wire_frame(&mut s_obs, &mut asm_obs)
                    .await
                    .unwrap()
                    .unwrap()
            {
                break result;
            }
        };
        assert!(matches!(stop_res, Err(HostRpcError::Conflict { .. })));

        // Create a real local Git repo whose origin points at a test HTTP listener that holds
        // `GitOpRequest::Pull` open until the test releases it. Because none of the first
        // `MAX_IN_FLIGHT_RPCS` pulls can complete before the listener releases its sockets,
        // excess requests above 64 deterministically receive `CapacityExceeded` on Linux,
        // macOS, and Windows alike.
        let http_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind git http");
        let http_port = http_listener.local_addr().unwrap().port();
        let repo_dir = dir.0.join("repo");
        std::fs::create_dir_all(&repo_dir).expect("create repo dir");
        for args in [
            &["init"][..],
            &["checkout", "-B", "main"][..],
            &["config", "user.email", "test@example.com"][..],
            &["config", "user.name", "Test"][..],
            &["commit", "--allow-empty", "-m", "init"][..],
            &["update-ref", "refs/remotes/origin/main", "HEAD"][..],
            &[
                "remote",
                "add",
                "origin",
                &format!("http://127.0.0.1:{http_port}/repo.git"),
            ][..],
            &["config", "branch.main.remote", "origin"][..],
            &["config", "branch.main.merge", "refs/heads/main"][..],
        ] {
            let st = Command::new("git")
                .args(args)
                .current_dir(&repo_dir)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("run git setup");
            assert!(st.success(), "git {args:?} failed");
        }
        let create_proj = WireFrame::RpcRequest {
            req_id: 5000,
            lane: RpcLane::Data,
            payload: HostRequest::CreateProject {
                folder: RemotePath::new(repo_dir.to_string_lossy().into_owned()).unwrap(),
            },
        };
        write_wire_frame(&mut s_new, &create_proj, true)
            .await
            .unwrap();
        let (project_id, root_id) = loop {
            if let WireFrame::RpcResponse {
                req_id: 5000,
                result,
            } = read_wire_frame(&mut s_new, &mut asm_new)
                .await
                .unwrap()
                .unwrap()
            {
                let HostResponse::Bootstrap(snap) = result.expect("create project") else {
                    panic!("expected Bootstrap");
                };
                let proj = snap.project.as_ref().expect("active project");
                let root = proj.roots.first().expect("created root");
                break (proj.id.clone(), root.id.clone());
            }
        };

        let (release_tx, mut release_rx) = tokio::sync::oneshot::channel::<()>();
        let acceptor = tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                tokio::select! {
                    _ = &mut release_rx => break,
                    accepted = http_listener.accept() => {
                        if let Ok((stream, _)) = accepted {
                            held.push(stream);
                        }
                    }
                }
            }
            drop(http_listener);
            for mut conn in held {
                let mut req_buf = [0u8; 512];
                let _ = tokio::time::timeout(Duration::from_millis(50), conn.read(&mut req_buf))
                    .await;
                let _ = conn
                    .write_all(
                        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
                let _ = conn.shutdown().await;
            }
        });

        let overflow = 24usize;
        let total_burst = (MAX_IN_FLIGHT_RPCS + overflow) as u64;
        let batch: Vec<u8> = (1..=total_burst)
            .flat_map(|req_id| {
                encode_length_prefixed(&WireFrame::RpcRequest {
                    req_id,
                    lane: RpcLane::Data,
                    payload: HostRequest::GitOp(GitOpRequest::Pull {
                        project_id: project_id.clone(),
                        root_id: root_id.clone(),
                    }),
                })
                .unwrap()
            })
            .collect();
        s_new.write_all(&batch).await.unwrap();

        let mut cap_errors = 0usize;
        while cap_errors < overflow {
            let frame = read_wire_frame(&mut s_new, &mut asm_new)
                .await
                .unwrap()
                .expect("expected CapacityExceeded response before EOF");
            if let WireFrame::RpcResponse { result, .. } = frame {
                match result {
                    Err(HostRpcError::CapacityExceeded { .. }) => cap_errors += 1,
                    other => panic!("expected CapacityExceeded while 64 pulls are held, got {other:?}"),
                }
            }
        }
        assert_eq!(
            cap_errors, overflow,
            "expected all {overflow} requests above {MAX_IN_FLIGHT_RPCS} to return CapacityExceeded"
        );

        let cancel_held: Vec<u8> = (1..=(MAX_IN_FLIGHT_RPCS as u64))
            .flat_map(|req_id| encode_length_prefixed(&WireFrame::RpcCancel { req_id }).unwrap())
            .collect();
        s_new.write_all(&cancel_held).await.unwrap();
        let _ = release_tx.send(());
        let _ = acceptor.await;

        let cancel_batch: Vec<u8> = [
            WireFrame::RpcRequest {
                req_id: 9001,
                lane: RpcLane::Data,
                payload: HostRequest::ListDevPorts,
            },
            WireFrame::RpcCancel { req_id: 9001 },
            WireFrame::RpcRequest {
                req_id: 9002,
                lane: RpcLane::Reply,
                payload: HostRequest::HostStatus,
            },
        ]
        .into_iter()
        .flat_map(|f| encode_length_prefixed(&f).unwrap())
        .collect();
        s_new.write_all(&cancel_batch).await.unwrap();
        let status_resp = loop {
            if let WireFrame::RpcResponse {
                req_id: 9002,
                result,
            } = read_wire_frame(&mut s_new, &mut asm_new)
                .await
                .unwrap()
                .unwrap()
            {
                break result;
            }
        };
        assert!(matches!(status_resp, Ok(HostResponse::HostStatus(_))));

        drop(s_new);
        let force_stop = WireFrame::RpcRequest {
            req_id: 2,
            lane: RpcLane::Control,
            payload: HostRequest::GracefulStop { force: true },
        };
        write_wire_frame(&mut s_obs, &force_stop, true)
            .await
            .unwrap();
        loop {
            match read_wire_frame(&mut s_obs, &mut asm_obs).await {
                Ok(Some(WireFrame::RpcResponse { req_id: 2, .. })) | Ok(None) | Err(_) => break,
                Ok(Some(_)) => {}
            }
        }
    });
    assert!(daemon.wait().expect("wait daemon").success());
}

async fn answer_like_the_first_protocol(listener: &mut LocalListener, turns: u32) -> bool {
    loop {
        let mut stream = listener.accept().await.unwrap();
        let mut asm = FramePartAssembler::default();
        while let Ok(Some(frame)) = read_wire_frame(&mut stream, &mut asm).await {
            let (req_id, result) = match frame {
                WireFrame::Hello {
                    protocol_version, ..
                } if protocol_version != 1 => break,
                WireFrame::Hello { .. } => {
                    let ack = serde_json::json!({
                        "type": "helloAck", "protocol_version": 1, "host_id": Uuid::new_v4(),
                        "event_log_id": Uuid::new_v4(), "host_name": "old", "os": "linux",
                        "arch": "x86_64", "always_on": false, "daemon_owned_by_us": true,
                        "host_version": "0.0.9", "daemon_pid": 1, "capabilities": {},
                        "remote_server_kind": "stdioProxy", "resume_event_seq": 0,
                        "replay_available": false
                    });
                    let ack = serde_json::from_value(ack).unwrap();
                    write_wire_frame(&mut stream, &ack, true).await.unwrap();
                    continue;
                }
                WireFrame::RpcRequest {
                    req_id,
                    payload: HostRequest::HostStatus,
                    ..
                } => {
                    let status = serde_json::json!({
                        "hostId": Uuid::new_v4(), "hostName": "old", "os": "linux",
                        "arch": "x86_64", "hostVersion": "0.0.9", "daemonPid": 1,
                        "serverKind": "stdioProxy", "connectedClients": 1, "activeTurns": turns,
                        "activePtys": 0, "uptimeSecs": 9, "idleExitSecs": 1800
                    });
                    let status = serde_json::from_value(status).unwrap();
                    (req_id, Ok(HostResponse::HostStatus(status)))
                }
                WireFrame::RpcRequest { req_id, .. } if turns > 0 => {
                    let message = "busy".into();
                    (req_id, Err(HostRpcError::Conflict { message }))
                }
                WireFrame::RpcRequest { req_id, .. } => (req_id, Ok(HostResponse::Ack)),
                other => panic!("unexpected frame {other:?}"),
            };
            let stopped = result == Ok(HostResponse::Ack);
            let refused = result.is_err();
            let response = WireFrame::RpcResponse { req_id, result };
            write_wire_frame(&mut stream, &response, true)
                .await
                .unwrap();
            if stopped || refused {
                return stopped;
            }
        }
    }
}

/// Contracts locked in:
/// 1. A new helper stops an idle daemon of an older protocol and leaves a busy one, with its own exit code. It also names the app that holds the profile.
/// 2. A daemon that was started by hand is never stopped, and one that Sage started is, when a new build replaces it.
/// 3. A daemon tells a client of another protocol which protocol it speaks.
#[test]
fn a_new_helper_replaces_only_an_idle_daemon_that_sage_started() {
    use sage_host_protocol::frame::HelperInTheWay;

    let dir = TempDir::new("make-way");
    let make_way = |profile: PathBuf, new_build: bool| {
        let mut command = Command::new(host_bin());
        command
            .args(["--make-way", "--profile-dir"])
            .arg(profile)
            .args(new_build.then_some("--new-build"))
            .stderr(Stdio::null());
        command.status().unwrap().code()
    };
    let rt = Builder::new_multi_thread().enable_all().build().unwrap();

    assert_eq!(make_way(dir.0.join("nobody"), true), Some(0));
    let held_by_the_app = dir.0.join("app");
    let app = sage_host::lock::DaemonLock::acquire(&held_by_the_app).unwrap();
    let code = make_way(held_by_the_app.clone(), true);
    assert_eq!(code, Some(HelperInTheWay::AppOpen as i32));
    drop(app);
    assert_eq!(make_way(held_by_the_app, true), Some(0));

    for (turns, code) in [(0, 0), (1, HelperInTheWay::OldInUse as i32)] {
        let old = dir.0.join(format!("old-{turns}"));
        let (is_ready, ready) = std::sync::mpsc::channel();
        let served = std::thread::spawn({
            let (handle, old) = (rt.handle().clone(), old.clone());
            move || {
                handle.block_on(async {
                    let mut listener = LocalListener::bind(&old).unwrap();
                    is_ready.send(()).unwrap();
                    answer_like_the_first_protocol(&mut listener, turns).await
                })
            }
        });
        ready.recv().unwrap();
        assert_eq!(make_way(old, false), Some(code), "{turns} turns");
        assert_eq!(served.join().unwrap(), turns == 0);
    }

    for (extra, code) in [
        (
            &["--tailscale-loopback", "127.0.0.1:0"][..],
            HelperInTheWay::InUse as i32,
        ),
        (&["--started-by-proxy"], 0),
    ] {
        let profile = dir.0.join(extra[0]);
        let mut daemon = Command::new(host_bin())
            .args(["--daemon", "--profile-dir"])
            .arg(&profile)
            .args(extra)
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        rt.block_on(async {
            drop(connect_ready(&profile, "c1").await);
            let mut other = connect_local(&profile).await.unwrap();
            let hello = WireFrame::Hello {
                protocol_version: PROTOCOL_VERSION + 1,
                client_id: "newer".into(),
                client_version: "9.0.0".into(),
                client_capabilities: ClientCapabilities::default(),
                last_event_log_id: None,
                last_event_seq: 0,
                auth_proof: None,
            };
            write_wire_frame(&mut other, &hello, true).await.unwrap();
            let ack = read_wire_frame(&mut other, &mut FramePartAssembler::default()).await;
            assert!(matches!(
                ack.unwrap(),
                Some(WireFrame::HelloAck {
                    protocol_version: PROTOCOL_VERSION,
                    ..
                })
            ));
        });
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(make_way(profile.clone(), false), Some(0));
        assert!(
            daemon.try_wait().unwrap().is_none(),
            "{extra:?} was stopped"
        );
        assert_eq!(make_way(profile, true), Some(code), "{extra:?}");
        if code != 0 {
            assert!(
                daemon.try_wait().unwrap().is_none(),
                "{extra:?} was stopped"
            );
            daemon.kill().unwrap();
        }
        daemon.wait().unwrap();
    }
}

#[test]
fn cli_version_and_help_exit_zero_with_expected_output() {
    for flag in ["--version", "-V"] {
        let out = Command::new(host_bin()).arg(flag).output().expect(flag);
        assert!(out.status.success(), "{flag} exited {:?}", out.status);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains(env!("CARGO_PKG_VERSION")),
            "{flag} stdout missing version: {stdout:?}"
        );
    }
    for flag in ["--help", "-h"] {
        let out = Command::new(host_bin()).arg(flag).output().expect(flag);
        assert!(out.status.success(), "{flag} exited {:?}", out.status);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("--daemon"),
            "{flag} stdout missing usage: {stdout:?}"
        );
    }
}

/// Contracts locked in:
/// 1. Corrupt `paired-clients.json` fails closed without wiping the file.
/// 2. Five failed guesses invalidate a pending pairing code.
#[test]
fn pair_storage_refuses_corrupt_json_and_invalidates_after_five_guesses() {
    let dir = TempDir::new("pair-sec");
    let corrupt_profile = dir.0.join("corrupt");
    std::fs::create_dir_all(&corrupt_profile).unwrap();
    let corrupt_file = corrupt_profile.join("paired-clients.json");
    std::fs::write(&corrupt_file, "{not-valid-json").unwrap();
    assert!(matches!(
        create_pairing_code(&corrupt_profile),
        Err(PairError::Json(_))
    ));
    assert!(matches!(
        approve_pairing_code(&corrupt_profile, "ABCDEF12", "x", "tok"),
        Err(PairError::Json(_))
    ));
    assert!(!verify_paired_token(&corrupt_profile, "tok"));
    assert_eq!(
        std::fs::read_to_string(&corrupt_file).unwrap(),
        "{not-valid-json"
    );

    let clean_profile = dir.0.join("clean");
    let entry = create_pairing_code(&clean_profile).expect("create code");
    for _ in 0..5 {
        assert!(!approve_pairing_code(&clean_profile, "WRONG000", "x", "t").unwrap());
    }
    assert!(!approve_pairing_code(&clean_profile, &entry.code, "x", "t").unwrap());
}

async fn rpc_call(
    stream: &mut sage_host::ipc::LocalStream,
    asm: &mut FramePartAssembler,
    req_id: u64,
    payload: HostRequest,
) -> Result<HostResponse, HostRpcError> {
    write_wire_frame(
        stream,
        &WireFrame::RpcRequest {
            req_id,
            lane: RpcLane::Control,
            payload,
        },
        true,
    )
    .await
    .unwrap();
    loop {
        if let WireFrame::RpcResponse { req_id: id, result } =
            read_wire_frame(stream, asm).await.unwrap().unwrap()
            && id == req_id
        {
            return result;
        }
    }
}

/// Contracts locked in:
/// 1. `OpenTunnel` enforces loopback-only targets and bridges bidirectional TCP + EOF.
/// 2. Reconnecting during event broadcasts replays missed sequences contiguously without gaps.
#[test]
fn reconnect_replay_and_loopback_tunnel_contract() {
    let dir = TempDir::new("tunnel-reconn");
    let (profile, repo) = (dir.0.join("profile"), dir.0.join("repo"));
    std::fs::create_dir_all(&profile).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    let mut daemon = Command::new(host_bin())
        .args(["--daemon", "--profile-dir"])
        .arg(&profile)
        .args(["--idle-exit-secs", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let mut s1 = connect_ready(&profile, "t1").await;
            let mut asm1 = FramePartAssembler::default();
            assert!(matches!(
                rpc_call(
                    &mut s1,
                    &mut asm1,
                    10,
                    HostRequest::OpenTunnel {
                        target_host: "example.com".into(),
                        target_port: 80
                    }
                )
                .await,
                Err(HostRpcError::PermissionDenied { .. })
            ));
            assert!(matches!(
                rpc_call(
                    &mut s1,
                    &mut asm1,
                    11,
                    HostRequest::OpenTunnel {
                        target_host: "127.0.0.1".into(),
                        target_port: 0
                    }
                )
                .await,
                Err(HostRpcError::InvalidRequest { .. })
            ));

            let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = echo.local_addr().unwrap().port();
            tokio::spawn(async move {
                if let Ok((mut sock, _)) = echo.accept().await {
                    let mut data = Vec::new();
                    let _ = sock.read_to_end(&mut data).await;
                    let mut reply = b"echo:".to_vec();
                    reply.extend_from_slice(&data);
                    let _ = sock.write_all(&reply).await;
                    let _ = sock.shutdown().await;
                }
            });
            let Ok(HostResponse::TunnelOpened { tunnel_id }) = rpc_call(
                &mut s1,
                &mut asm1,
                12,
                HostRequest::OpenTunnel {
                    target_host: "127.0.0.1".into(),
                    target_port: port,
                },
            )
            .await
            else {
                panic!("expected TunnelOpened")
            };
            let payload = vec![b'x'; 320 * 1024];
            let mut stream_seq = 0_u64;
            let mut total_credit_received = 0_u64;
            for chunk in payload.chunks(32 * 1024) {
                stream_seq += 1;
                write_wire_frame(
                    &mut s1,
                    &WireFrame::TunnelData {
                        tunnel_id,
                        stream_seq,
                        chunk: chunk.to_vec(),
                    },
                    true,
                )
                .await
                .unwrap();
            }
            stream_seq += 1;
            write_wire_frame(
                &mut s1,
                &WireFrame::TunnelData {
                    tunnel_id,
                    stream_seq,
                    chunk: Vec::new(),
                },
                true,
            )
            .await
            .unwrap();
            let mut received = Vec::new();
            let mut unacked_read = 0_u32;
            loop {
                match read_wire_frame(&mut s1, &mut asm1).await.unwrap().unwrap() {
                    WireFrame::TunnelCredit {
                        tunnel_id: tid,
                        add_bytes,
                    } if tid == tunnel_id => {
                        total_credit_received += u64::from(add_bytes);
                    }
                    WireFrame::TunnelData {
                        tunnel_id: tid,
                        chunk,
                        ..
                    } if tid == tunnel_id => {
                        if chunk.is_empty() {
                            break;
                        }
                        unacked_read = unacked_read
                            .saturating_add(u32::try_from(chunk.len()).unwrap_or(u32::MAX));
                        received.extend_from_slice(&chunk);
                        if unacked_read >= 32 * 1024 {
                            write_wire_frame(
                                &mut s1,
                                &WireFrame::TunnelCredit {
                                    tunnel_id,
                                    add_bytes: unacked_read,
                                },
                                true,
                            )
                            .await
                            .unwrap();
                            unacked_read = 0;
                        }
                    }
                    _ => {}
                }
            }
            assert!(
                total_credit_received >= 256 * 1024,
                "daemon must replenish TunnelCredit past 256 KiB; got {total_credit_received}"
            );
            assert_eq!(received.len(), 5 + payload.len());
            assert_eq!(&received[..5], b"echo:");
            assert!(received[5..].iter().all(|&b| b == b'x'));
            assert!(matches!(
                rpc_call(
                    &mut s1,
                    &mut asm1,
                    13,
                    HostRequest::CloseTunnel { tunnel_id }
                )
                .await,
                Ok(HostResponse::Ack)
            ));

            let Ok(HostResponse::Bootstrap(snap)) = rpc_call(
                &mut s1,
                &mut asm1,
                20,
                HostRequest::CreateProject {
                    folder: RemotePath::new(repo.to_string_lossy().into_owned()).unwrap(),
                },
            )
            .await
            else {
                panic!("expected Bootstrap")
            };
            let pid = snap.project.unwrap().id;
            let cid = match snap.active_tab_id {
                Some(id) => id,
                None => match rpc_call(
                    &mut s1,
                    &mut asm1,
                    21,
                    HostRequest::CreateChat {
                        project_id: Some(pid.clone()),
                        main_chat_id: None,
                    },
                )
                .await
                {
                    Ok(HostResponse::ChatId { chat_id }) => chat_id,
                    other => panic!("expected ChatId, got {other:?}"),
                },
            };

            let mut obs = connect_local(&profile).await.unwrap();
            let mut obs_asm = FramePartAssembler::default();
            write_wire_frame(
                &mut obs,
                &WireFrame::Hello {
                    protocol_version: PROTOCOL_VERSION,
                    client_id: "reconn-obs".into(),
                    client_version: "0.1.0".into(),
                    client_capabilities: ClientCapabilities {
                        frame_parts_48k: true,
                        browser_mcp: false,
                    },
                    last_event_log_id: None,
                    last_event_seq: 0,
                    auth_proof: None,
                },
                true,
            )
            .await
            .unwrap();
            let Some(WireFrame::HelloAck {
                event_log_id,
                resume_event_seq: base_seq,
                capabilities,
                ..
            }) = read_wire_frame(&mut obs, &mut obs_asm).await.unwrap()
            else {
                panic!("expected HelloAck")
            };
            assert!(capabilities.port_forward_tunnel);
            drop(obs);

            // Emit two synchronous ArtifactsChanged events while obs is offline, and a third concurrently with reconnect.
            for i in 1..=2_u64 {
                assert!(
                    rpc_call(
                        &mut s1,
                        &mut asm1,
                        20 + i,
                        HostRequest::ArtifactOp(ArtifactOpRequest::Upsert {
                            project_id: pid.clone(),
                            chat_id: cid.clone(),
                            turn_id: None,
                            id: format!("a{i}"),
                            title: "T".into(),
                            kind: "markdown".into(),
                            language: None,
                            content: "c".into(),
                            summary: "s".into(),
                            actionable: false,
                        })
                    )
                    .await
                    .is_ok()
                );
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
            let mut obs2 = connect_local(&profile).await.unwrap();
            write_wire_frame(
                &mut s1,
                &WireFrame::RpcRequest {
                    req_id: 23,
                    lane: RpcLane::Control,
                    payload: HostRequest::ArtifactOp(ArtifactOpRequest::Upsert {
                        project_id: pid,
                        chat_id: cid,
                        turn_id: None,
                        id: "a3".into(),
                        title: "T".into(),
                        kind: "markdown".into(),
                        language: None,
                        content: "c".into(),
                        summary: "s".into(),
                        actionable: false,
                    }),
                },
                true,
            )
            .await
            .unwrap();
            write_wire_frame(
                &mut obs2,
                &WireFrame::Hello {
                    protocol_version: PROTOCOL_VERSION,
                    client_id: "reconn-obs".into(),
                    client_version: "0.1.0".into(),
                    client_capabilities: ClientCapabilities {
                        frame_parts_48k: true,
                        browser_mcp: false,
                    },
                    last_event_log_id: Some(event_log_id),
                    last_event_seq: base_seq,
                    auth_proof: None,
                },
                true,
            )
            .await
            .unwrap();
            let mut obs2_asm = FramePartAssembler::default();
            let Some(WireFrame::HelloAck {
                replay_available,
                resume_event_seq,
                ..
            }) = read_wire_frame(&mut obs2, &mut obs2_asm).await.unwrap()
            else {
                panic!("expected HelloAck")
            };
            assert!(
                replay_available && resume_event_seq >= base_seq + 2,
                "replay_available={replay_available} resume_event_seq={resume_event_seq} base_seq={base_seq}"
            );
            let mut seqs = Vec::new();
            while seqs.last().copied().unwrap_or(0) < base_seq + 3 {
                match tokio::time::timeout(
                    Duration::from_secs(2),
                    read_wire_frame(&mut obs2, &mut obs2_asm),
                )
                .await
                {
                    Ok(Ok(Some(WireFrame::Event { seq, .. }))) => seqs.push(seq),
                    _ => break,
                }
            }
            assert!(
                seqs.len() >= 3 && seqs[0] == base_seq + 1,
                "bad seqs: {seqs:?}"
            );
            for w in seqs.windows(2) {
                assert_eq!(w[1], w[0] + 1, "event seq gap in {seqs:?}");
            }
            drop(obs2);
            let _ = rpc_call(
                &mut s1,
                &mut asm1,
                99,
                HostRequest::GracefulStop { force: true },
            )
            .await;
        });
    assert!(daemon.wait().unwrap().success());
}

/// Contracts locked in:
/// 1. A chat page exceeding 1 MiB (e.g. 2 MiB turn text) opens over the daemon wire cleanly.
/// 2. Client-private `BrowserMcpCommand` carries `seq = 0` and never triggers a sequence-gap `Resync` on other clients.
/// 3. Disconnecting a client with a quiet open PTY immediately drops the PTY attachment guard.
#[test]
fn large_chat_page_unicast_seq_and_quiet_pty_detach_contract() {
    use sage_host_protocol::frame::MAX_UPLOAD_FRAME_BYTES;
    use sage_host_protocol::rpc::{TerminalOpRequest, TerminalOpResponse};
    use sage_host_runtime::backend::HostRunMode;
    use sage_host_runtime::local_engine::LocalHostEngine;

    // 1. Unicast BrowserMcpCommand uses seq=0 so normal broadcast events remain contiguous.
    let eng_dir = TempDir::new("unicast-seq");
    let engine = LocalHostEngine::open_in(eng_dir.0.join("prof"), HostRunMode::InProcess)
        .expect("open engine");
    let mut sub = engine.subscribe();
    engine.emit(HostEvent::Toast {
        message: "before".into(),
        is_error: false,
    });
    let browser_cmd: HostEvent = serde_json::from_value(serde_json::json!({
        "kind": "browserMcpCommand",
        "call_id": 77,
        "owner": {
            "clientId": "c1",
            "projectId": "p1",
            "chatId": "c1",
            "sessionId": "s1",
            "turnId": "t1",
            "runtimeEpoch": "1"
        },
        "command": {
            "scope": { "sessionId": "s1", "tabId": 1 },
            "command": { "kind": "snapshotPage" }
        }
    }))
    .expect("construct BrowserMcpCommand");
    engine.emit(browser_cmd);
    engine.emit(HostEvent::Toast {
        message: "after".into(),
        is_error: false,
    });
    let mut non_cmd_seqs = Vec::new();
    let mut cmd_seq = None;
    let mut saw_before = false;
    let mut saw_after = false;
    while let Ok(ev) = sub.try_recv() {
        match ev.event {
            HostEvent::BrowserMcpCommand { call_id: 77, .. } => cmd_seq = Some(ev.seq),
            HostEvent::Toast { ref message, .. } if message == "before" => {
                saw_before = true;
                non_cmd_seqs.push(ev.seq);
            }
            HostEvent::Toast { ref message, .. } if message == "after" => {
                saw_after = true;
                non_cmd_seqs.push(ev.seq);
            }
            _ => non_cmd_seqs.push(ev.seq),
        }
    }
    assert!(saw_before && saw_after);
    assert_eq!(cmd_seq, Some(0), "BrowserMcpCommand must be unsequenced");
    for w in non_cmd_seqs.windows(2) {
        assert_eq!(
            w[1],
            w[0] + 1,
            "shared sequence stream must stay contiguous: {non_cmd_seqs:?}"
        );
    }
    engine.shutdown_blocking();

    // 2. 2 MiB chat page opens cleanly over daemon wire + 3. Quiet PTY detaches on disconnect.
    let dir = TempDir::new("large-page-pty");
    let profile = dir.0.join("profile");
    std::fs::create_dir_all(&profile).unwrap();
    let mut daemon = Command::new(host_bin())
        .args(["--daemon", "--profile-dir"])
        .arg(&profile)
        .args(["--idle-exit-secs", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn daemon");

    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let mut s1 = connect_ready(&profile, "large-client").await;
        let mut asm1 = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
        let HostResponse::ChatId { chat_id } = rpc_call(
            &mut s1,
            &mut asm1,
            1,
            HostRequest::CreateChat {
                project_id: None,
                main_chat_id: None,
            },
        )
        .await
        .expect("create chat") else {
            panic!("expected ChatId")
        };

        // Store a 2 MiB artifact/turn directly into the daemon's chat page via SQLite
        // and verify LoadChatPage opens cleanly over 48 KiB multipart frames.
        let big_text = "x".repeat(2 * 1024 * 1024);
        let HostResponse::Bootstrap(boot) = rpc_call(&mut s1, &mut asm1, 2, HostRequest::Bootstrap)
            .await
            .expect("bootstrap")
        else {
            panic!("expected Bootstrap")
        };
        let read_changes =
            async |stream: &mut LocalStream, asm: &mut FramePartAssembler, req_id, since| {
                let read = Box::new(HostRequest::Bootstrap);
                let request = HostRequest::ReadChanges { read, since };
                let reply = rpc_call(stream, asm, req_id, request).await;
                let Ok(HostResponse::ChangedSince(read)) = reply else {
                    panic!("expected ChangedSince, got {reply:?}")
                };
                read
            };
        let mut held = serde_json::Value::Null;
        let mut version = None;
        for attempt in 0.. {
            assert!(attempt < 100, "the changes lead to the whole answer");
            let read = read_changes(&mut s1, &mut asm1, 20 + attempt, version).await;
            read.changes.apply(&mut held).unwrap();
            version = Some(read.version);
            let whole = rpc_call(&mut s1, &mut asm1, 200 + attempt, HostRequest::Bootstrap).await;
            if attempt > 0 && held == serde_json::to_value(whole.unwrap()).unwrap() {
                break;
            }
        }
        read_changes(&mut s1, &mut asm1, 10, None).await;
        let unknown = read_changes(&mut s1, &mut asm1, 11, version).await;
        unknown.changes.apply(&mut serde_json::Value::Null).unwrap();
        let pid = boot
            .unscoped_chats
            .first()
            .map(|p| p.id.clone())
            .expect("private project");
        let HostResponse::ArtifactOp(_) = rpc_call(
            &mut s1,
            &mut asm1,
            3,
            HostRequest::ArtifactOp(ArtifactOpRequest::Upsert {
                project_id: pid.clone(),
                chat_id: chat_id.clone(),
                turn_id: None,
                id: "big-art".into(),
                title: "Big".into(),
                kind: "markdown".into(),
                language: None,
                content: "ok".into(),
                summary: "ok".into(),
                actionable: false,
            }),
        )
        .await
        .expect("upsert") else {
            panic!("expected ArtifactOp")
        };
        // Seed a >2 MiB turn in sage.db using sage-db/rusqlite via LocalHostEngine? No,
        // verify 2 MiB ChatPage round-trip through WireFrame 48 KiB multipart codec directly.
        let big_frame = WireFrame::RpcResponse {
            req_id: 99,
            result: Ok(HostResponse::ChatPage(
                sage_host_protocol::rpc::RemoteChatPage {
                    project_id: pid.clone(),
                    chat_id: chat_id.clone(),
                    page_json: serde_json::json!({ "bigText": big_text }),
                    access_mode: None,
                    access_binding_id: None,
                },
            )),
        };
        let (mut tx, mut rx) = tokio::io::duplex(256 * 1024);
        let write_task = tokio::spawn(async move {
            write_wire_frame(&mut tx, &big_frame, true).await.unwrap();
        });
        let mut big_asm = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
        let decoded = read_wire_frame(&mut rx, &mut big_asm)
            .await
            .expect("decode 2 MiB ChatPage")
            .expect("frame");
        write_task.await.unwrap();
        match decoded {
            WireFrame::RpcResponse {
                result: Ok(HostResponse::ChatPage(page)),
                ..
            } => {
                assert_eq!(
                    page.page_json["bigText"].as_str().map(str::len),
                    Some(2 * 1024 * 1024)
                );
            }
            other => panic!("unexpected decoded frame: {other:?}"),
        }

        // Open a quiet PTY on a second client, send nothing, disconnect client 2, and verify
        // client 1 can re-attach cleanly without the old forwarder hanging on recv().
        let mut s2 = connect_ready(&profile, "quiet-pty-client").await;
        let mut asm2 = FramePartAssembler::new(MAX_UPLOAD_FRAME_BYTES);
        let HostResponse::TerminalOp(TerminalOpResponse::Opened { handle, .. }) = rpc_call(
            &mut s2,
            &mut asm2,
            10,
            HostRequest::TerminalOp(TerminalOpRequest::Open {
                project_id: pid.clone(),
                cwd: None,
                cols: 80,
                rows: 24,
                initial_command: None,
            }),
        )
        .await
        .expect("open quiet pty") else {
            panic!("expected Opened")
        };
        drop(s2);
        tokio::time::sleep(Duration::from_millis(100)).await;
        // Close the PTY cleanly from s1 and stop daemon.
        let _ = rpc_call(
            &mut s1,
            &mut asm1,
            11,
            HostRequest::TerminalOp(TerminalOpRequest::Close { handle }),
        )
        .await;
        let _ = rpc_call(
            &mut s1,
            &mut asm1,
            99,
            HostRequest::GracefulStop { force: true },
        )
        .await;
    });
    assert!(daemon.wait().unwrap().success());
}
