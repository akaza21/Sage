//! `sage-host --tailscale-loopback` contracts (Section 8.4 #18 & end-to-end TLS WSS):
//! 1. Non-loopback `--tailscale-loopback` bind (`0.0.0.0`) fails closed at startup.
//! 2. Forged `Tailscale-User-Login` + missing/wrong paired token returns `401 Unauthorized`.
//! 3. `capabilities.tailscale_serve == true` when enabled, and full TLS `pair_with_host` +
//!    `upload_prompt_attachment` + `TailscaleWssTransport` + `RemoteHostSession` RPC works.
//! 4. An open app shares its own engine: over SSH and paired, until the device is removed.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rcgen::generate_simple_self_signed;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sage_acp_core::visibility::{is_chat_visible, is_window_minimized};
use sage_host::ipc::{LocalStream, connect_local, read_wire_frame, write_wire_frame};
use sage_host::pair::{create_pairing_code, forget_paired_device, paired_devices};
use sage_host::share::SharedComputer;
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::frame::{ClientCapabilities, PROTOCOL_VERSION, RpcLane, WireFrame};
use sage_host_protocol::id::RemotePath;
use sage_host_protocol::route::{HostConnectError, RouteKind};
use sage_host_protocol::rpc::{HostRequest, HostResponse, HostRpcError, TerminalOpRequest};
use sage_host_runtime::backend::{HostBackend, HostRunMode};
use sage_host_runtime::local_engine::LocalHostEngine;
use sage_remote_transport::TransportError;
use sage_remote_transport::session_mux::{RemoteHostSession, SessionConfig};
use sage_remote_transport::session_wire::{TransportConnector, WireTransportStream};
use sage_remote_transport::tailscale_transport::{
    CredentialStore, TailscaleWssTransport, TlsClientOptions, pair_with_host,
    upload_prompt_attachment,
};
use tokio::runtime::Builder;
use uuid::Uuid;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sage-ts-loopback-{tag}-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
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

fn send_raw_http(addr: SocketAddr, raw_req: &str) -> (u16, String) {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    s.write_all(raw_req.as_bytes()).unwrap();
    s.flush().unwrap();
    let mut resp = String::new();
    let _ = s.read_to_string(&mut resp);
    let status = resp
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .unwrap_or(0);
    (status, resp)
}

fn spawn_tls_bridge(
    upstream_loopback: SocketAddr,
    hostname: &str,
) -> (SocketAddr, Arc<rustls::RootCertStore>) {
    let cert = generate_simple_self_signed(vec![hostname.to_owned()]).unwrap();
    let cert_der: CertificateDer<'static> = cert.cert.der().clone();
    let key_der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));

    let mut roots = rustls::RootCertStore::empty();
    roots.add(cert_der.clone()).unwrap();

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let server_cfg = Arc::new(
        rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert_der], key_der)
            .unwrap(),
    );

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        while let Ok((tcp_in, _)) = listener.accept() {
            let cfg = Arc::clone(&server_cfg);
            std::thread::spawn(move || {
                let Ok(mut tls_conn) = rustls::ServerConnection::new(cfg) else {
                    return;
                };
                let mut tcp_in = tcp_in;
                if tls_conn.complete_io(&mut tcp_in).is_err() {
                    return;
                }
                let Ok(mut upstream) = TcpStream::connect(upstream_loopback) else {
                    return;
                };
                let _ = tcp_in.set_nonblocking(true);
                let _ = upstream.set_nonblocking(true);
                let mut tls = rustls::Stream::new(&mut tls_conn, &mut tcp_in);
                let mut buf = [0_u8; 8192];
                loop {
                    let mut progressed = false;
                    match tls.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let _ = upstream.write_all(&buf[..n]);
                            let _ = upstream.flush();
                            progressed = true;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => break,
                    }
                    match upstream.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if tls.write_all(&buf[..n]).is_err() || tls.flush().is_err() {
                                break;
                            }
                            progressed = true;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(_) => break,
                    }
                    if !progressed {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
            });
        }
    });
    (proxy_addr, Arc::new(roots))
}

struct WssConnector {
    wss_url: String,
    token: String,
    tls: TlsClientOptions,
}

impl TransportConnector for WssConnector {
    fn connect(
        &self,
    ) -> sage_remote_transport::session_wire::BoxFuture<
        '_,
        Result<WireTransportStream, TransportError>,
    > {
        let wss_url = self.wss_url.clone();
        let token = self.token.clone();
        let tls = self.tls.clone();
        Box::pin(async move {
            let (reader, writer) = TailscaleWssTransport::connect(&wss_url, &token, &tls).await?;
            Ok(WireTransportStream {
                reader: Box::new(reader),
                writer: Box::new(writer),
                route: RouteKind::TailscaleServeWss { url: wss_url },
                guard: None,
                sign_in: None,
            })
        })
    }
}

#[test]
fn tailscale_loopback_rejects_non_loopback_bind_header_spoof_and_serves_wss_rpc() {
    let bad_bind = Command::new(host_bin())
        .args(["--daemon", "--tailscale-loopback", "0.0.0.0:8443"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(!bad_bind.success(), "must refuse non-127.0.0.1 bind");

    let dir = TempDir::new("e2e");
    let profile = dir.0.join("profile");
    std::fs::create_dir_all(&profile).unwrap();

    let mut daemon = Command::new(host_bin())
        .args(["--daemon", "--profile-dir"])
        .arg(&profile)
        .args(["--tailscale-loopback", "127.0.0.1:0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();

    let addr_file = profile.join("run").join("tailscale-loopback.addr");
    let deadline = Instant::now() + Duration::from_secs(6);
    let ts_addr: SocketAddr = loop {
        if let Ok(raw) = std::fs::read_to_string(&addr_file)
            && let Ok(parsed) = raw.trim().parse::<SocketAddr>()
        {
            break parsed;
        }
        assert!(
            Instant::now() < deadline,
            "tailscale-loopback never wrote addr"
        );
        std::thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(ts_addr.ip(), std::net::Ipv4Addr::LOCALHOST);

    // Forged Tailscale-User-Login + loopback without valid paired token -> 401 Unauthorized.
    for req in [
        "POST /sage/v1/ws-ticket HTTP/1.1\r\nHost: 127.0.0.1\r\nTailscale-User-Login: admin@example.com\r\nContent-Length: 2\r\n\r\n{}",
        "POST /sage/v1/ws-ticket HTTP/1.1\r\nHost: 127.0.0.1\r\nTailscale-User-Login: admin@example.com\r\nAuthorization: Bearer wrong-token\r\nContent-Length: 2\r\n\r\n{}",
        "POST /sage/v1/attachments HTTP/1.1\r\nHost: 127.0.0.1\r\nTailscale-User-Login: admin@example.com\r\nContent-Length: 3\r\n\r\nabc",
        "GET /sage/v1/ws HTTP/1.1\r\nHost: 127.0.0.1\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nTailscale-User-Login: admin@example.com\r\n\r\n",
    ] {
        let (status, _) = send_raw_http(ts_addr, req);
        assert_eq!(status, 401, "expected 401 for spoofed request: {req}");
    }

    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        // Local IPC HelloAck reports capabilities.tailscale_serve == true.
        let mut ipc = connect_local(&profile).await.unwrap();
        write_wire_frame(
            &mut ipc,
            &WireFrame::Hello {
                protocol_version: PROTOCOL_VERSION,
                client_id: "ipc-check".into(),
                client_version: "0.1.0".into(),
                client_capabilities: ClientCapabilities {
                    frame_parts_48k: true,
                    browser_mcp: false,
                    ..ClientCapabilities::default()
                },
                last_event_log_id: None,
                last_event_seq: 0,
                auth_proof: None,
            },
            true,
        )
        .await
        .unwrap();
        let mut asm = FramePartAssembler::default();
        let Some(WireFrame::HelloAck {
            capabilities,
            host_id,
            ..
        }) = read_wire_frame(&mut ipc, &mut asm).await.unwrap()
        else {
            panic!("expected HelloAck");
        };
        assert!(capabilities.tailscale_serve);
        drop(ipc);

        // Full TLS TailscaleWssTransport pairing, attachment upload, and HostStatus RPC.
        let (tls_addr, roots) = spawn_tls_bridge(ts_addr, "peer.tailnet.ts.net");
        let tls_opts = TlsClientOptions {
            custom_roots: Some(roots),
            connect_addr: Some(tls_addr),
        };
        let wss_url = format!("wss://peer.tailnet.ts.net:{}", tls_addr.port());
        let cred_store = CredentialStore::in_dir(dir.0.join("creds"));
        let pairing = create_pairing_code(&profile).unwrap();

        let cred = pair_with_host(&wss_url, &pairing.code, "laptop", &cred_store, &tls_opts)
            .await
            .expect("pair succeeds");
        assert_eq!(cred.host_id, host_id);
        assert_eq!(cred_store.load(host_id).unwrap().unwrap().token, cred.token);

        upload_prompt_attachment(
            &wss_url,
            &cred.token,
            "up-1",
            "image/png",
            b"\x89PNG\r\n",
            &tls_opts,
        )
        .await
        .expect("https attachment upload succeeds");

        // Expired/wrong token yields terminal AuthExpired (401).
        let bad_upload = upload_prompt_attachment(
            &wss_url,
            "expired-token",
            "up-2",
            "image/png",
            b"png",
            &tls_opts,
        )
        .await
        .unwrap_err();
        assert!(matches!(
            bad_upload,
            TransportError::Connect(HostConnectError::AuthExpired)
        ));

        let sess = RemoteHostSession::connect_once(
            Arc::new(WssConnector {
                wss_url,
                token: cred.token,
                tls: tls_opts,
            }),
            SessionConfig {
                client_id: "wss-client".into(),
                client_version: "0.1.0".into(),
                expected_host_id: Some(host_id),
                auth_proof: None,
            },
        )
        .await
        .expect("WSS session connects");
        let HostResponse::HostStatus(st) = sess
            .call("wss-client", HostRequest::HostStatus)
            .await
            .unwrap()
        else {
            panic!("expected HostStatus");
        };
        assert_eq!(st.host_id, host_id);
        sess.shutdown();

        let disconnect_deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < disconnect_deadline {
            if let Ok(status) = sage_host::control::query_status(&profile).await
                && status.connected_clients == 0
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    });

    let stop = Command::new(host_bin())
        .args(["--stop", "--profile-dir"])
        .arg(&profile)
        .status()
        .unwrap();
    assert!(stop.success());
    let exit = daemon.wait().unwrap();
    assert!(exit.success());
}

#[test]
fn an_open_app_is_shared_until_the_device_is_removed() {
    let dir = TempDir::new("shared");
    let profile = dir.0.join("profile");
    let engine = LocalHostEngine::open_in(profile.clone(), HostRunMode::InProcess).unwrap();
    let engine = Arc::new(engine);
    let host_id = engine.host_instance_id();

    let rt = Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let shared = SharedComputer::start(Arc::clone(&engine)).await.unwrap();
        let port = shared.local_port();
        assert!(sage_host::control::query_status(&profile).await.is_ok());

        let upstream = SocketAddr::from(([127, 0, 0, 1], port));
        let (tls_addr, roots) = spawn_tls_bridge(upstream, "peer.tailnet.ts.net");
        let tls = TlsClientOptions {
            custom_roots: Some(roots),
            connect_addr: Some(tls_addr),
        };
        let wss_url = format!("wss://peer.tailnet.ts.net:{}", tls_addr.port());
        let credentials = CredentialStore::in_dir(dir.0.join("creds"));
        let code = create_pairing_code(&profile).unwrap();
        assert!(code.can_pair(&[]));
        let paired = pair_with_host(&wss_url, &code.code, "laptop", &credentials, &tls)
            .await
            .unwrap();
        let devices = paired_devices(&profile).unwrap();
        assert_eq!(devices[0].label, "laptop");
        assert!(!code.can_pair(&devices));

        let connect = || {
            RemoteHostSession::connect_once(
                Arc::new(WssConnector {
                    wss_url: wss_url.clone(),
                    token: paired.token.clone(),
                    tls: tls.clone(),
                }),
                SessionConfig {
                    client_id: "laptop".into(),
                    client_version: "0.1.0".into(),
                    expected_host_id: Some(host_id),
                    auth_proof: None,
                },
            )
        };
        let ends = async |session: Arc<RemoteHostSession>| {
            let ending = async {
                let status = || session.call("laptop", HostRequest::HostStatus);
                while status().await.is_ok() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            };
            tokio::time::timeout(Duration::from_secs(5), ending)
                .await
                .expect("the open connection ends");
        };
        let session = connect().await.unwrap();
        let status = session.call("laptop", HostRequest::HostStatus).await;
        assert!(matches!(status, Ok(HostResponse::HostStatus(_))));
        assert!(
            sage_host::control::request_stop(&profile, false)
                .await
                .is_err()
        );
        let open_terminal = || {
            HostRequest::TerminalOp(TerminalOpRequest::Open {
                project_id: String::new(),
                cwd: None,
                cols: 80,
                rows: 24,
                initial_command: None,
            })
        };
        let mut over_ssh = connect_local(&profile).await.unwrap();
        let hello = WireFrame::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: "desk".into(),
            client_version: "0.1.0".into(),
            client_capabilities: ClientCapabilities::default(),
            last_event_log_id: None,
            last_event_seq: 0,
            auth_proof: None,
        };
        write_wire_frame(&mut over_ssh, &hello, true).await.unwrap();
        shared.disconnect_devices();
        ends(session).await;
        let ask = WireFrame::rpc_request(1, RpcLane::Control, open_terminal());
        write_wire_frame(&mut over_ssh, &ask, true).await.unwrap();
        let mut parts = FramePartAssembler::new(1 << 20);
        while !matches!(
            read_wire_frame(&mut over_ssh, &mut parts).await.unwrap(),
            Some(WireFrame::RpcResponse { result: Ok(_), .. })
        ) {}

        let session = connect().await.unwrap();
        session.call("laptop", open_terminal()).await.unwrap();
        assert_eq!(engine.active_pty_count(), 2);
        forget_paired_device(&profile, &devices[0].token_sha256).unwrap();
        shared.devices_changed();
        ends(session).await;
        assert_eq!(engine.active_pty_count(), 1, "only the device's own ends");
        assert!(connect().await.is_err());

        shared.stop().await;
        assert!(sage_host::control::query_status(&profile).await.is_err());
        let again = SharedComputer::start(Arc::clone(&engine)).await.unwrap();
        assert_eq!(again.local_port(), port);
        again.stop().await;
    });
    drop(rt);
}

#[test]
fn an_open_app_keeps_its_window_and_ends_what_other_computers_started() {
    let dir = TempDir::new("guests");
    let profile = dir.0.join("profile");
    let engine = LocalHostEngine::open_in(profile.clone(), HostRunMode::InProcess).unwrap();
    let engine = Arc::new(engine);
    let open_project = |name: &str| {
        let folder = dir.0.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        engine.create_project(&folder).unwrap().project.unwrap().id
    };
    let (far, near) = (open_project("far"), open_project("near"));
    let project_in_app = || engine.bootstrap().unwrap().project.unwrap().id;
    let near_chat = engine.create_chat(&near).unwrap();
    engine.set_shown_chats([near_chat.clone()]);

    let rt = Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let shared = SharedComputer::start(Arc::clone(&engine)).await.unwrap();
        let hello = |client: &str| WireFrame::Hello {
            protocol_version: PROTOCOL_VERSION,
            client_id: client.into(),
            client_version: "0.1.0".into(),
            client_capabilities: ClientCapabilities::default(),
            auth_proof: None,
            last_event_log_id: None,
            last_event_seq: 0,
        };
        let ask = async |stream: &mut LocalStream, payload: HostRequest| {
            let request = WireFrame::rpc_request(1, RpcLane::Data, payload);
            let mut parts = FramePartAssembler::new(1 << 20);
            write_wire_frame(stream, &request, true).await.unwrap();
            loop {
                let frame = read_wire_frame(stream, &mut parts).await.unwrap().unwrap();
                if let WireFrame::RpcResponse { result, .. } = frame {
                    return result.unwrap();
                }
            }
        };
        let mut guest = connect_local(&profile).await.unwrap();
        write_wire_frame(&mut guest, &hello("guest"), true)
            .await
            .unwrap();
        let switch = HostRequest::SwitchProject {
            target_project_id: far.clone(),
        };
        for request in [switch, HostRequest::Bootstrap] {
            let HostResponse::Bootstrap(seen) = ask(&mut guest, request).await else {
                panic!("expected a bootstrap");
            };
            assert_eq!(seen.project.unwrap().id, far);
        }
        let second_folder = dir.0.join("far-too");
        std::fs::create_dir_all(&second_folder).unwrap();
        let add_folder = HostRequest::AddProjectRoot {
            project_id: far.clone(),
            folder: RemotePath::new(second_folder.to_string_lossy()).unwrap(),
        };
        let HostResponse::ProjectSummary(grown) = ask(&mut guest, add_folder).await else {
            panic!("expected the project");
        };
        assert_eq!(grown.roots.len(), 2);
        assert_eq!(project_in_app(), near);

        let far_chat = engine.create_chat(&far).unwrap();
        let shown = HostRequest::SetShownChats {
            chat_ids: vec![far_chat.clone()],
        };
        ask(&mut guest, shown).await;
        assert!(is_chat_visible(&near_chat) && is_chat_visible(&far_chat));

        let terminal = HostRequest::TerminalOp(TerminalOpRequest::Open {
            project_id: far.clone(),
            cwd: None,
            cols: 80,
            rows: 24,
            initial_command: None,
        });
        ask(&mut guest, terminal).await;
        assert_eq!(engine.active_pty_count(), 1);

        let mut silent = connect_local(&profile).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        shared.stop().await;
        let _ = write_wire_frame(&mut silent, &hello("late"), true).await;
        assert!(!matches!(
            read_wire_frame(&mut silent, &mut FramePartAssembler::new(1 << 20)).await,
            Ok(Some(_))
        ));
        assert_eq!(engine.active_pty_count(), 0);
        assert!(is_chat_visible(&near_chat) && !is_chat_visible(&far_chat));
        assert!(!is_window_minimized());
    });
}

#[test]
fn tailscale_http_attachment_binds_ws_client_ownership_and_rejects_cross_client() {
    let dir = TempDir::new("attach-owner");
    let profile = dir.0.join("profile");
    let ws = dir.0.join("ws");
    std::fs::create_dir_all(&ws).unwrap();
    let engine =
        Arc::new(LocalHostEngine::open_in(profile.clone(), HostRunMode::InProcess).unwrap());
    let host_id = engine.host_instance_id();
    let pid = engine.create_project(&ws).unwrap().project.unwrap().id;
    let cid = engine.create_chat(&pid).unwrap();

    let rt = Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let shared = SharedComputer::start(Arc::clone(&engine)).await.unwrap();
        let upstream = SocketAddr::from(([127, 0, 0, 1], shared.local_port()));
        let (tls_addr, roots) = spawn_tls_bridge(upstream, "peer.tailnet.ts.net");
        let tls = TlsClientOptions {
            custom_roots: Some(roots),
            connect_addr: Some(tls_addr),
        };
        let wss_url = format!("wss://peer.tailnet.ts.net:{}", tls_addr.port());
        let creds_a = CredentialStore::in_dir(dir.0.join("creds-a"));
        let creds_b = CredentialStore::in_dir(dir.0.join("creds-b"));

        let code_a = create_pairing_code(&profile).unwrap();
        let paired_a = pair_with_host(&wss_url, &code_a.code, "laptop-a", &creds_a, &tls)
            .await
            .unwrap();
        let code_b = create_pairing_code(&profile).unwrap();
        let paired_b = pair_with_host(&wss_url, &code_b.code, "laptop-b", &creds_b, &tls)
            .await
            .unwrap();

        let sess_a = RemoteHostSession::connect_once(
            Arc::new(WssConnector {
                wss_url: wss_url.clone(),
                token: paired_a.token.clone(),
                tls: tls.clone(),
            }),
            SessionConfig {
                client_id: "ws-client-a".into(),
                client_version: "0.2.0".into(),
                expected_host_id: Some(host_id),
                auth_proof: None,
            },
        )
        .await
        .unwrap();
        let sess_b = RemoteHostSession::connect_once(
            Arc::new(WssConnector {
                wss_url: wss_url.clone(),
                token: paired_b.token.clone(),
                tls: tls.clone(),
            }),
            SessionConfig {
                client_id: "ws-client-b".into(),
                client_version: "0.2.0".into(),
                expected_host_id: Some(host_id),
                auth_proof: None,
            },
        )
        .await
        .unwrap();

        // Client A stages an attachment via HTTPS without X-Sage-Client-Id; listener binds it
        // to Client A's authenticated WS session ("ws-client-a"), never hardcoded "tailscale-upload".
        upload_prompt_attachment(
            &wss_url,
            &paired_a.token,
            "up-ts-owner",
            "image/png",
            b"\x89PNG\r\n",
            &tls,
        )
        .await
        .expect("HTTPS attachment upload succeeds for Client A");

        // Client B attempting to spoof Client A's X-Sage-Client-Id over HTTP gets 403 Forbidden.
        let spoof_req = format!(
            "POST /sage/v1/attachments HTTP/1.1\r\n\
             Host: 127.0.0.1\r\n\
             Authorization: Bearer {}\r\n\
             X-Sage-Client-Id: ws-client-a\r\n\
             X-Sage-Upload-Id: up-spoof\r\n\
             X-Sage-Chunk-Index: 0\r\n\
             X-Sage-Total-Chunks: 1\r\n\
             X-Sage-Media-Type: image/png\r\n\
             Content-Length: 4\r\n\r\nPNG!",
            paired_b.token
        );
        let (spoof_status, _) = send_raw_http(upstream, &spoof_req);
        assert_eq!(
            spoof_status, 403,
            "cross-device X-Sage-Client-Id spoof must return 403"
        );

        let send_prompt = |upload_id: &str| HostRequest::SendPrompt {
            client_intent_id: Default::default(),
            project_id: pid.clone(),
            chat_id: cid.clone(),
            binding_id: "missing-binding".into(),
            model_id: None,
            effort: None,
            access_mode: serde_json::from_value(serde_json::json!("ask")).unwrap(),
            prompt_text: "inspect".into(),
            staged_attachment_ids: vec![upload_id.to_owned()],
        };

        // Cross-client WS SendPrompt by Client B is rejected with PermissionDenied.
        let cross_err = sess_b
            .call("ws-client-b", send_prompt("up-ts-owner"))
            .await
            .unwrap_err();
        assert!(
            matches!(cross_err, HostRpcError::PermissionDenied { .. }),
            "expected PermissionDenied for cross-client attachment access, got {cross_err:?}"
        );

        // Owning WS Client A passes verify_owner AND consumes take_staged (fails later on missing
        // harness binding, NOT PermissionDenied or NotFound).
        let owner_first = sess_a
            .call("ws-client-a", send_prompt("up-ts-owner"))
            .await
            .unwrap_err();
        assert!(
            !matches!(
                owner_first,
                HostRpcError::PermissionDenied { .. } | HostRpcError::NotFound { .. }
            ),
            "owning WS client must pass attachment ownership & take_staged, got {owner_first:?}"
        );

        // Re-sending with the already-consumed upload_id now yields NotFound, proving take_staged succeeded.
        let owner_second = sess_a
            .call("ws-client-a", send_prompt("up-ts-owner"))
            .await
            .unwrap_err();
        assert!(
            matches!(owner_second, HostRpcError::NotFound { .. }),
            "consumed upload must return NotFound on reuse, got {owner_second:?}"
        );

        sess_a.shutdown();
        sess_b.shutdown();
        shared.stop().await;
    });
}
