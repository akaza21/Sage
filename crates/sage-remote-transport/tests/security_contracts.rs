//! Security & containment contracts (Section 8.4 #16, #17, #19, #21):
//! 1. Table-driven SSH option/shell injection rejection & safe argv construction.
//! 2. Probe-first bootstrap & 1-bit SHA-256 tamper refusal.
//! 3. HTTPS/WSS downgrade & loopback refusal before opening any socket.
//! 4. Local-OS-verified SOCKS5 proxy & PortForwardLease loopback scoping + cap 8.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use sage_host_protocol::route::{BootstrapStage, HostConnectError, SshTarget};
use sage_remote_transport::TransportError;
use sage_remote_transport::bootstrap::{
    ReleaseChecksum, RemoteBootstrapExecutor, RemoteExecFuture, ensure_remote_binary,
    parse_remote_probe, verify_sha256,
};
use sage_remote_transport::socks_proxy::{
    BoxedTunnelStream, LocalSocks5Proxy, LoopbackTunnelDialer,
};
use sage_remote_transport::ssh_argv::{
    ControlMasterOptions, build_control_child_args, build_control_master_args,
    build_direct_child_ssh_args, build_direct_port_forward_args,
    build_direct_port_forward_args_checked, build_direct_ssh_args, build_port_forward_args,
    supports_control_master, validate_ssh_target,
};
use sage_remote_transport::ssh_transport::{
    PortForwardLease, PortForwardRegistry, classify_ssh_stderr,
};
use sage_remote_transport::tailscale_transport::{
    CredentialStore, TlsClientOptions, enforce_wss_url, mint_ws_ticket, pair_with_host,
    upload_prompt_attachment,
};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::runtime::Builder;
use uuid::Uuid;

#[test]
fn ssh_target_and_argv_reject_injection_table_and_enforce_safe_flags() {
    type BadTargetCase = (
        &'static str,
        Option<&'static str>,
        Option<&'static str>,
        Option<&'static str>,
    );
    let bad_targets: &[BadTargetCase] = &[
        ("", None, None, None),
        ("-oProxyCommand=calc", None, None, None),
        ("host;rm -rf /", None, None, None),
        ("host|cat /etc/passwd", None, None, None),
        ("$(whoami)", None, None, None),
        ("host`id`", None, None, None),
        ("host\nHost *", None, None, None),
        ("host\0evil", None, None, None),
        ("host with space", None, None, None),
        ("user@host", None, None, None),
        ("ok.host", Some("-oLocalCommand=id"), None, None),
        ("ok.host", Some("user;id"), None, None),
        ("ok.host", Some("u@x"), None, None),
        ("ok.host", None, Some("-badkey"), None),
        ("ok.host", None, Some("id;rm"), None),
        ("ok.host", None, None, Some("-Jevil")),
        ("ok.host", None, None, Some("jump|nc")),
    ];
    for &(host, user, identity, jump) in bad_targets {
        let candidate = SshTarget {
            user: user.map(str::to_owned),
            host: host.to_owned(),
            port: None,
            identity_file: identity.map(str::to_owned),
            proxy_jump: jump.map(str::to_owned),
        };
        assert!(
            validate_ssh_target(&candidate).is_err(),
            "expected injection rejection for host={host:?} user={user:?}"
        );
        assert!(
            build_control_master_args(
                &candidate,
                Path::new("/tmp/cm"),
                ControlMasterOptions::default()
            )
            .is_err()
        );
        assert!(
            build_direct_ssh_args(&candidate, ControlMasterOptions::default(), &["echo", "ok"])
                .is_err()
        );
    }

    let valid = SshTarget::new(
        Some("dev".into()),
        "gpu-box.internal",
        Some(2222),
        Some("/home/dev/.ssh/id_ed25519".into()),
        Some("bastion".into()),
    )
    .expect("valid target");
    let master: Vec<String> = build_control_master_args(
        &valid,
        Path::new("/tmp/cm-1"),
        ControlMasterOptions::sso(true),
    )
    .unwrap()
    .into_iter()
    .map(|s| s.to_string_lossy().into_owned())
    .collect();
    for required in [
        "BatchMode=no",
        "StrictHostKeyChecking=accept-new",
        "RemoteCommand=none",
        "RequestTTY=no",
        "ConnectTimeout=60",
        "ControlMaster=auto",
        "ControlPersist=60",
        "ClearAllForwardings=yes",
        "PermitLocalCommand=no",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
        "--",
        "dev@gpu-box.internal",
    ] {
        assert!(master.iter().any(|a| a == required), "missing {required}");
    }
    assert!(
        !master
            .iter()
            .any(|a| a.contains("StrictHostKeyChecking=no"))
    );

    let child: Vec<String> = build_control_child_args(
        &valid,
        Path::new("/tmp/cm-1"),
        &["sage-host", "--stdio-proxy"],
    )
    .unwrap()
    .into_iter()
    .map(|s| s.to_string_lossy().into_owned())
    .collect();
    assert_eq!(&child[0..2], ["-F", "none"]);
    assert!(child.iter().any(|a| a == "ProxyCommand=false"));
    assert!(build_port_forward_args(&valid, Path::new("/tmp/cm-1"), false, 0, 3000).is_err());

    let direct: Vec<String> = build_direct_ssh_args(
        &valid,
        ControlMasterOptions::sso(true),
        &["sage-host", "--stdio-proxy"],
    )
    .unwrap()
    .into_iter()
    .map(|s| s.to_string_lossy().into_owned())
    .collect();
    for required in [
        "BatchMode=no",
        "StrictHostKeyChecking=accept-new",
        "RequestTTY=no",
        "ConnectTimeout=60",
        "ClearAllForwardings=yes",
        "PermitLocalCommand=no",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=3",
        "IdentitiesOnly=yes",
        "--",
        "dev@gpu-box.internal",
        "sage-host",
        "--stdio-proxy",
    ] {
        assert!(direct.iter().any(|a| a == required), "missing {required}");
    }
    for forbidden in [
        "ControlMaster=auto",
        "ControlPersist=60",
        "RemoteCommand=none",
        "ProxyCommand=false",
        "StrictHostKeyChecking=no",
        "-F",
        "-N",
    ] {
        assert!(
            !direct
                .iter()
                .any(|a| a == forbidden || a.starts_with("ControlPath=")),
            "unexpected {forbidden} in direct ssh args"
        );
    }

    assert!(
        build_direct_port_forward_args(&valid, ControlMasterOptions::default(), 0, 3000).is_err()
    );
    let direct_fwd: Vec<String> =
        build_direct_port_forward_args(&valid, ControlMasterOptions::default(), 41234, 3000)
            .unwrap()
            .into_iter()
            .map(|s| s.to_string_lossy().into_owned())
            .collect();
    for required in [
        "ExitOnForwardFailure=yes",
        "-N",
        "-L",
        "127.0.0.1:41234:127.0.0.1:3000",
        "--",
        "dev@gpu-box.internal",
    ] {
        assert!(
            direct_fwd.iter().any(|a| a == required),
            "missing {required}"
        );
    }
    assert!(
        !direct_fwd
            .iter()
            .any(|a| a == "ClearAllForwardings=yes" || a == "-F" || a.starts_with("ControlPath="))
    );
    assert_eq!(supports_control_master(), !cfg!(windows));

    // Windows direct child spawns without an attached askpass env must force BatchMode=yes.
    let sso_askpass = ControlMasterOptions::sso(true);
    assert_eq!(sso_askpass.batch_only(), ControlMasterOptions::sso(false));
    for (has_env, expected_batch) in [(false, "BatchMode=yes"), (true, "BatchMode=no")] {
        let child_direct: Vec<String> = build_direct_child_ssh_args(
            &valid,
            sso_askpass,
            has_env,
            &["sage-host", "--stdio-proxy"],
        )
        .unwrap()
        .into_iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
        assert!(child_direct.iter().any(|a| a == expected_batch));
        let fwd_direct: Vec<String> =
            build_direct_port_forward_args_checked(&valid, sso_askpass, has_env, 41234, 3000)
                .unwrap()
                .into_iter()
                .map(|s| s.to_string_lossy().into_owned())
                .collect();
        assert!(fwd_direct.iter().any(|a| a == expected_batch));
    }

    assert_eq!(
        classify_ssh_stderr("Permission denied (publickey)."),
        Some(HostConnectError::AuthFailed)
    );
    assert_eq!(
        classify_ssh_stderr(
            "getsockname failed: Not a socket\r\nRead from remote host: Unknown error"
        ),
        None
    );
}

struct MockScriptExec {
    probe_stdout: String,
    fail_download_with_tamper: bool,
    downloads_attempted: AtomicUsize,
}

impl RemoteBootstrapExecutor for MockScriptExec {
    fn exec_script<'a>(&'a self, script: &'a str) -> RemoteExecFuture<'a, String> {
        Box::pin(async move {
            if script.contains("uname -s") {
                return Ok(self.probe_stdout.clone());
            }
            self.downloads_attempted.fetch_add(1, Ordering::Relaxed);
            if self.fail_download_with_tamper {
                return Err(TransportError::Connect(
                    HostConnectError::BinaryVerifyFailed,
                ));
            }
            Ok(String::new())
        })
    }

    fn upload_and_install<'a>(
        &'a self,
        _script: &'a str,
        _payload: &'a [u8],
    ) -> RemoteExecFuture<'a, ()> {
        Box::pin(async { Ok(()) })
    }
}

#[test]
fn bootstrap_probes_before_download_and_refuses_single_bit_sha256_tamper() {
    let payload = b"sage-host-binary-image-bytes-v1";
    let digest = Sha256::digest(payload);
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    let hex_static: &'static str = Box::leak(hex.clone().into_boxed_str());
    assert!(verify_sha256(payload, &hex).is_ok());

    let mut tampered = payload.to_vec();
    tampered[0] ^= 0x01;
    assert!(matches!(
        verify_sha256(&tampered, &hex),
        Err(HostConnectError::BinaryVerifyFailed)
    ));

    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let probe_sock = "Linux\nx86_64\nSOCK=1\nBIN=/home/u/.sage/bin/sage-host-0.1.0\nVER=\n";
        let exec_existing = MockScriptExec {
            probe_stdout: probe_sock.into(),
            fail_download_with_tamper: false,
            downloads_attempted: AtomicUsize::new(0),
        };
        let mut stages = Vec::new();
        let res = ensure_remote_binary(
            &exec_existing,
            "0.1.0",
            Some(&ReleaseChecksum {
                target: "x86_64-unknown-linux-gnu",
                sha256_hex: hex_static,
                download_url: "https://example.invalid/sage-host",
            }),
            Some((payload, &hex)),
            &mut |st| stages.push(st),
        )
        .await
        .expect("existing socket short-circuits download");
        assert!(res.used_existing);
        assert_eq!(stages, vec![BootstrapStage::CheckingBinary]);
        assert_eq!(exec_existing.downloads_attempted.load(Ordering::Relaxed), 0);

        let probe_missing = "Linux\naarch64\nSOCK=0\nBIN=/home/u/.sage/bin/sage-host-0.1.0\nVER=\n";
        assert!(
            !parse_remote_probe(probe_missing, "0.1.0")
                .unwrap()
                .has_live_sock
        );
        let exec_tamper = MockScriptExec {
            probe_stdout: probe_missing.into(),
            fail_download_with_tamper: true,
            downloads_attempted: AtomicUsize::new(0),
        };
        let err = ensure_remote_binary(
            &exec_tamper,
            "0.1.0",
            Some(&ReleaseChecksum {
                target: "aarch64-unknown-linux-gnu",
                sha256_hex: hex_static,
                download_url: "https://example.invalid/sage-host",
            }),
            Some((&tampered, &hex)),
            &mut |_| {},
        )
        .await
        .unwrap_err();
        assert!(matches!(
            err,
            TransportError::Connect(HostConnectError::BinaryVerifyFailed)
        ));
    });
}

#[test]
fn tailscale_transport_refuses_insecure_ws_or_http_and_loopback_urls() {
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    let dir = std::env::temp_dir().join(format!("sage-creds-{}", Uuid::new_v4()));
    let store = CredentialStore::in_dir(dir.clone());
    let tls = TlsClientOptions::default();

    for bad in [
        "ws://gpu.tailnet.ts.net/sage/v1/ws",
        "http://gpu.tailnet.ts.net/sage/v1/pair",
        "wss://127.0.0.1:8443/sage/v1/ws",
        "wss://localhost:8443/sage/v1/ws",
        "wss://[::1]:8443/sage/v1/ws",
        "wss://user:pass@gpu.tailnet.ts.net/sage/v1/ws",
    ] {
        assert!(
            enforce_wss_url(bad).is_err(),
            "accepted forbidden URL {bad}"
        );
        rt.block_on(async {
            assert!(
                pair_with_host(bad, "ABCD1234", "d", &store, &tls)
                    .await
                    .is_err()
            );
            assert!(mint_ws_ticket(bad, "tok", &tls).await.is_err());
            assert!(
                upload_prompt_attachment(bad, "tok", "up1", "image/png", b"png", &tls)
                    .await
                    .is_err()
            );
        });
    }
    let _ = std::fs::remove_dir_all(dir);
}

struct EchoTunnelDialer {
    echo_port: u16,
    calls: AtomicUsize,
}

impl LoopbackTunnelDialer for EchoTunnelDialer {
    fn dial_loopback(
        &self,
        _target_port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedTunnelStream, TransportError>> + Send + '_>> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let p = self.echo_port;
        Box::pin(async move {
            let stream = TcpStream::connect(("127.0.0.1", p)).await?;
            Ok(Box::new(stream) as BoxedTunnelStream)
        })
    }
}

async fn socks_connect_attempt(
    proxy: std::net::SocketAddr,
    atyp: u8,
    host_bytes: &[u8],
    port: u16,
) -> (u8, Option<TcpStream>) {
    let mut s = TcpStream::connect(proxy).await.unwrap();
    s.write_all(&[0x05, 0x01, 0x00]).await.unwrap();
    let mut method = [0_u8; 2];
    s.read_exact(&mut method).await.unwrap();
    assert_eq!(method, [0x05, 0x00]);

    let mut req = vec![0x05, 0x01, 0x00, atyp];
    if atyp == 0x03 {
        req.push(host_bytes.len() as u8);
    }
    req.extend_from_slice(host_bytes);
    req.extend_from_slice(&port.to_be_bytes());
    s.write_all(&req).await.unwrap();

    let mut resp = [0_u8; 10];
    s.read_exact(&mut resp).await.unwrap();
    let rep = resp[1];
    (rep, (rep == 0x00).then_some(s))
}

#[test]
fn socks_proxy_and_port_forward_enforce_loopback_scoping_and_cap_of_8() {
    // PortForwardLease cap at 8, loopback enforcement, and release on Drop.
    let reg = Arc::new(PortForwardRegistry::default());
    assert!(PortForwardLease::new(30001, 0, Arc::clone(&reg), None).is_err());
    let mut leases = Vec::new();
    for i in 0..8_u16 {
        leases.push(PortForwardLease::new(40000 + i, 3000 + i, Arc::clone(&reg), None).unwrap());
    }
    assert!(matches!(
        PortForwardLease::new(40099, 3099, Arc::clone(&reg), None),
        Err(TransportError::CapacityExceeded { max: 8 })
    ));
    drop(leases.pop());
    assert!(PortForwardLease::new(40099, 3099, Arc::clone(&reg), None).is_ok());

    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let echo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_port = echo_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = echo_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0_u8; 32];
                    if let Ok(n) = s.read(&mut buf).await {
                        let _ = s.write_all(&buf[..n]).await;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                });
            }
        });

        let dialer = Arc::new(EchoTunnelDialer {
            echo_port,
            calls: AtomicUsize::new(0),
        });
        let proxy = LocalSocks5Proxy::bind(dialer.clone()).await.unwrap();

        // Forbidden non-loopback and link-local targets never invoke tunnel dialer.
        for (atyp, host) in [
            (0x01_u8, &[169_u8, 254, 169, 254][..]),
            (0x01, &[8, 8, 8, 8][..]),
            (0x03, b"example.com"),
            (
                0x04,
                &[0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1][..],
            ),
        ] {
            let (rep, _) = socks_connect_attempt(proxy.addr(), atyp, host, 80).await;
            assert_eq!(rep, 0x02);
        }
        assert_eq!(dialer.calls.load(Ordering::Relaxed), 0);

        // Allowed localhost / 127.0.0.1 / ::1 route through tunnel and cap at 8 concurrent.
        let mut active_streams = Vec::new();
        for i in 0..8_usize {
            let (atyp, host): (u8, &[u8]) = match i % 3 {
                0 => (0x03, b"localhost"),
                1 => (0x01, &[127, 0, 0, 1]),
                _ => (0x04, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]),
            };
            let (rep, stream) = socks_connect_attempt(proxy.addr(), atyp, host, 3000).await;
            assert_eq!(rep, 0x00);
            let mut s = stream.unwrap();
            s.write_all(b"ping").await.unwrap();
            let mut out = [0_u8; 4];
            s.read_exact(&mut out).await.unwrap();
            assert_eq!(&out, b"ping");
            active_streams.push(s);
        }
        let (overflow_rep, _) = socks_connect_attempt(proxy.addr(), 0x03, b"localhost", 3000).await;
        assert_ne!(overflow_rep, 0x00);
        drop(active_streams);
    });
}
