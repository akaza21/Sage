//! Security & containment contracts (Section 8.4 #16, #17, #19, #21):
//! 1. Table-driven SSH option/shell injection rejection, control dir checks & stderr classification.
//! 2. Probe-first bootstrap (version + live status) & 1-bit SHA-256 tamper refusal.
//! 3. HTTPS/WSS downgrade, loopback & pinned TailnetName refusal before opening any socket.
//! 4. Local-OS-verified SOCKS5 proxy loopback scoping, distinct-port cap 8 & JoinSet drop abort.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use sage_host_protocol::frame::HelperInTheWay;
use sage_host_protocol::id::{HostInstanceId, RemoteArch, RemoteOsKind};
use sage_host_protocol::route::{BootstrapStage, HostConnectError, SshTarget};
use sage_remote_transport::bootstrap::{
    LocalHelper, ReleaseChecksum, RemoteBootstrapExecutor, RemoteExecFuture, RemoteShell,
    ensure_remote_binary, host_version_line, remote_probe_script, verify_sha256,
};
use sage_remote_transport::socks_proxy::{
    BoxedTunnelStream, LocalSocks5Proxy, LoopbackTunnelDialer,
};
use sage_remote_transport::ssh_argv::{
    ControlMasterOptions, build_control_child_args, build_control_exit_args,
    build_control_master_args, build_direct_child_ssh_args, build_direct_ssh_args,
    supports_control_master, validate_ssh_target,
};
use sage_remote_transport::ssh_transport::{
    MAX_CONTROL_SOCKET_PATH_BYTES, classify_ssh_stderr, ensure_secure_control_dir,
    make_control_socket_path,
};
use sage_remote_transport::tailscale_discovery::parse_tailscale_status_json;
use sage_remote_transport::tailscale_serve::{RouteHolder, parse_route_holder};
use sage_remote_transport::tailscale_transport::{
    CredentialStore, PairedHostCredential, TailscaleWssTransport, TlsClientOptions,
    enforce_wss_url, mint_ws_ticket, pair_with_host, upload_prompt_attachment,
};
use sage_remote_transport::{TailscaleCliError, TransportError};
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
    assert!(child.iter().any(|a| a == "ClearAllForwardings=yes"));

    let exit_args: Vec<String> = build_control_exit_args(&valid, Path::new("/tmp/s-0123456789ab"))
        .unwrap()
        .into_iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    assert_eq!(&exit_args[0..2], ["-F", "none"]);
    assert!(exit_args.windows(2).any(|w| w == ["-O", "exit"]));
    assert!(exit_args.iter().any(|a| a == "ClearAllForwardings=yes"));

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
    }

    // S2-P1-3: short s-<12hex> control socket path + refusal of overlong path and non-dir/symlink.
    let short_sock = make_control_socket_path(Path::new("/tmp/sage-ctl"), &valid, Uuid::new_v4())
        .expect("short control socket path");
    let fname = short_sock.file_name().unwrap().to_string_lossy();
    assert!(fname.starts_with("s-") && fname.len() == 14);
    assert!(short_sock.as_os_str().len() <= MAX_CONTROL_SOCKET_PATH_BYTES);
    let long_dir = Path::new("/tmp").join("a".repeat(MAX_CONTROL_SOCKET_PATH_BYTES));
    assert!(make_control_socket_path(&long_dir, &valid, Uuid::new_v4()).is_err());

    let ctl_root = std::env::temp_dir().join(format!("sage-ctl-test-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&ctl_root).unwrap();
    let regular_file = ctl_root.join("not-a-dir");
    std::fs::write(&regular_file, b"x").unwrap();
    assert!(ensure_secure_control_dir(&regular_file).is_err());
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let real_dir = ctl_root.join("real");
        std::fs::create_dir(&real_dir).unwrap();
        let link = ctl_root.join("link");
        symlink(&real_dir, &link).unwrap();
        assert!(ensure_secure_control_dir(&link).is_err());
        let ok_dir = ensure_secure_control_dir(&ctl_root.join("priv")).unwrap();
        let mode = std::fs::symlink_metadata(&ok_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o700);
    }
    let _ = std::fs::remove_dir_all(&ctl_root);

    // S2-P2-3: only exit 255 + OpenSSH auth rejection patterns classify as AuthFailed.
    for (code, stderr, expected) in [
        (
            Some(255),
            "Permission denied (publickey).",
            Some(HostConnectError::AuthFailed),
        ),
        (
            Some(255),
            "Permission denied (keyboard-interactive).",
            Some(HostConnectError::AuthFailed),
        ),
        (
            Some(255),
            "Too many authentication failures",
            Some(HostConnectError::AuthFailed),
        ),
        (
            Some(255),
            "Warning: Identity file C:/Users/me/no key not accessible: No such file or directory.\r\nme@box: Permission denied (publickey).",
            Some(HostConnectError::KeyFileUnreadable {
                file: "C:/Users/me/no key".into(),
            }),
        ),
        (Some(1), "Permission denied (publickey).", None),
        (
            Some(1),
            "mkdir: cannot create directory '/root/.sage': Permission denied",
            None,
        ),
        (
            Some(255),
            "mkdir: cannot create directory '/root/.sage': Permission denied",
            None,
        ),
        (
            Some(255),
            "getsockname failed: Not a socket\r\nRead from remote host: Unknown error",
            None,
        ),
    ] {
        let error = classify_ssh_stderr(code, stderr);
        assert_eq!(error, expected, "code={code:?} stderr={stderr:?}");
        if let Some(error) = error {
            assert!(error.is_refused_sign_in() && error.needs_a_person());
        }
    }
}

struct MockScriptExec {
    probe_stdout: String,
    fail_download_with_tamper: bool,
    downloads_attempted: AtomicUsize,
    upload_error: Mutex<Option<TransportError>>,
}

impl RemoteBootstrapExecutor for MockScriptExec {
    fn exec_script<'a>(
        &'a self,
        _shell: RemoteShell,
        script: &'a str,
    ) -> RemoteExecFuture<'a, String> {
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
        _shell: RemoteShell,
        _script: &'a str,
        _payload: &'a [u8],
    ) -> RemoteExecFuture<'a, ()> {
        Box::pin(async { self.upload_error.lock().unwrap().take().map_or(Ok(()), Err) })
    }
}

struct NoPosixShell {
    powershell_answer: Option<&'static str>,
    powershell_error: &'static str,
    uploads: Mutex<Vec<RemoteShell>>,
}

impl RemoteBootstrapExecutor for NoPosixShell {
    fn exec_script<'a>(
        &'a self,
        shell: RemoteShell,
        _script: &'a str,
    ) -> RemoteExecFuture<'a, String> {
        Box::pin(async move {
            let answer = self.powershell_answer.map(str::to_owned);
            answer
                .filter(|_| shell == RemoteShell::PowerShell)
                .ok_or_else(|| TransportError::Bootstrap {
                    stage: BootstrapStage::CheckingBinary,
                    detail: match shell {
                        RemoteShell::PowerShell => self.powershell_error.to_owned(),
                        RemoteShell::Posix => "'sh' is not recognized".to_owned(),
                    },
                })
        })
    }

    fn upload_and_install<'a>(
        &'a self,
        shell: RemoteShell,
        _script: &'a str,
        _payload: &'a [u8],
    ) -> RemoteExecFuture<'a, ()> {
        self.uploads.lock().unwrap().push(shell);
        Box::pin(async { Ok(()) })
    }
}

#[tokio::test]
async fn a_computer_without_a_posix_shell_is_asked_in_powershell() {
    let helper_file = std::env::temp_dir().join(format!("sage-helper-{}", Uuid::new_v4()));
    std::fs::write(&helper_file, b"helper").unwrap();
    let sha256_hex: String = Sha256::digest(b"helper")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let path = helper_file.clone();
    let find = move |os, arch| {
        assert_eq!((os, arch), (RemoteOsKind::Windows, RemoteArch::X86_64));
        Ok(LocalHelper { path, sha256_hex })
    };
    let windows = NoPosixShell {
        powershell_answer: Some(
            "\r\nWindows_NT\r\nAMD64\r\nBIN=\"C:\\Users\\A B\\h.exe\"\r\nVER=\r\n\r\nSAGE_EXIT=0\r\n",
        ),
        powershell_error: "",
        uploads: Mutex::default(),
    };
    let installed = ensure_remote_binary(&windows, "0.1.0", None, find, &mut |_| {})
        .await
        .unwrap();
    assert_eq!(installed.remote_path, "\"C:\\Users\\A B\\h.exe\"");
    assert_eq!(*windows.uploads.lock().unwrap(), [RemoteShell::PowerShell]);
    std::fs::remove_file(helper_file).unwrap();

    for (powershell_error, shown) in [
        ("powershell.exe: not found", "'sh' is not recognized"),
        (
            "noise SAGE_ERROR=Access is denied.\r\n",
            "Access is denied.",
        ),
    ] {
        let failing = NoPosixShell {
            powershell_answer: None,
            powershell_error,
            uploads: Mutex::default(),
        };
        let find = |_, _| Err(String::new());
        let refused = ensure_remote_binary(&failing, "0.1.0", None, find, &mut |_| {}).await;
        let Err(TransportError::Bootstrap { detail, .. }) = refused else {
            panic!("the probe must fail");
        };
        assert_eq!(detail, shown);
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

    let helper_file = std::env::temp_dir().join(format!("sage-helper-{}", Uuid::new_v4()));
    std::fs::write(&helper_file, payload).unwrap();
    let local = |hex: &str| {
        let helper = LocalHelper {
            path: helper_file.clone(),
            sha256_hex: hex.to_owned(),
        };
        move |_, _| Ok(helper)
    };

    let probe_script = remote_probe_script("0.1.0").unwrap();
    assert!(probe_script.contains("\"$BIN\" --make-way"));

    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        // S2-P2-4: stale socket alone (VER empty) MUST NOT skip install/upgrade.
        let probe_stale_sock = "Linux\nx86_64\nBIN=/home/u/.sage/bin/sage-host-0.1.0\nVER=\n";
        let exec_stale = MockScriptExec {
            probe_stdout: probe_stale_sock.into(),
            fail_download_with_tamper: false,
            downloads_attempted: AtomicUsize::new(0),
            upload_error: Mutex::default(),
        };
        let res_stale = ensure_remote_binary(
            &exec_stale,
            "0.1.0",
            Some(&ReleaseChecksum {
                target: "x86_64-unknown-linux-gnu",
                sha256_hex: hex_static,
                download_url: "https://example.invalid/sage-host",
            }),
            local(&hex),
            &mut |_| {},
        )
        .await
        .expect("stale socket without matching version triggers install");
        assert!(!res_stale.used_existing);
        assert_eq!(exec_stale.downloads_attempted.load(Ordering::Relaxed), 1);

        // Version-matched binary short-circuits download.
        let probe_matched = format!(
            "Linux\nx86_64\nBIN=/home/u/.sage/bin/sage-host-0.1.0\nVER={}\nSUM={hex}\nWAY=0\n",
            host_version_line("0.1.0")
        );
        let exec_existing = MockScriptExec {
            probe_stdout: probe_matched.clone(),
            fail_download_with_tamper: false,
            downloads_attempted: AtomicUsize::new(0),
            upload_error: Mutex::default(),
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
            local(&hex),
            &mut |st| stages.push(st),
        )
        .await
        .expect("version-matched binary short-circuits download");
        assert!(res.used_existing);
        assert_eq!(stages, vec![BootstrapStage::CheckingBinary]);
        assert_eq!(exec_existing.downloads_attempted.load(Ordering::Relaxed), 0);

        // A helper of another build is replaced, and one that speaks an older protocol counts as none.
        let other_build = probe_matched.replace(&hex, &"0".repeat(64));
        let old_protocol = probe_matched.replace(&host_version_line("0.1.0"), "sage-host 0.1.0");
        for probe_stdout in [other_build.clone(), old_protocol.clone()] {
            let exec = MockScriptExec {
                probe_stdout,
                fail_download_with_tamper: false,
                downloads_attempted: AtomicUsize::new(0),
                upload_error: Mutex::default(),
            };
            let replaced =
                ensure_remote_binary(&exec, "0.1.0", None, local(&hex), &mut |_| {}).await;
            assert!(!replaced.unwrap().used_existing);
        }

        // A working helper is used when its replacement fails, unless the connection itself is gone.
        let disk_full = || TransportError::Bootstrap {
            stage: BootstrapStage::CheckingBinary,
            detail: "No space left on device".into(),
        };
        let lost = TransportError::Connect(HostConnectError::Transport("connection lost".into()));
        let not_ours = HelperInTheWay::OldNotOurs;
        let wrong_protocol = other_build.replace("WAY=0", "WAY=45");
        for (probe_stdout, upload_error, used_existing) in [
            (&other_build, disk_full(), Some(true)),
            (&other_build, TransportError::Timeout, Some(true)),
            (&other_build, HelperInTheWay::InUse.into(), Some(true)),
            (&other_build, HelperInTheWay::OldInUse.into(), None),
            (&other_build, lost, None),
            (&old_protocol, disk_full(), None),
            (&wrong_protocol, not_ours.into(), None),
        ] {
            let shown = upload_error.to_string();
            let exec = MockScriptExec {
                probe_stdout: probe_stdout.clone(),
                fail_download_with_tamper: false,
                downloads_attempted: AtomicUsize::new(0),
                upload_error: Mutex::new(Some(upload_error)),
            };
            let got = ensure_remote_binary(&exec, "0.1.0", None, local(&hex), &mut |_| {}).await;
            assert_eq!(
                got.as_ref().ok().map(|b| b.used_existing),
                used_existing,
                "{shown}"
            );
            if let Err(err) = got {
                assert_eq!(err.to_string(), shown);
            }
        }

        let probe_missing = "Linux\naarch64\nBIN=/home/u/.sage/bin/sage-host-0.1.0\nVER=\n";
        let exec_tamper = MockScriptExec {
            probe_stdout: probe_missing.into(),
            fail_download_with_tamper: true,
            downloads_attempted: AtomicUsize::new(0),
            upload_error: Mutex::default(),
        };
        let err = ensure_remote_binary(
            &exec_tamper,
            "0.1.0",
            Some(&ReleaseChecksum {
                target: "aarch64-unknown-linux-gnu",
                sha256_hex: hex_static,
                download_url: "https://example.invalid/sage-host",
            }),
            local(&hex),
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
    // S2-P2-7: pinned TailnetName mismatch refuses connection before dialing, and
    // PairedHostCredential keeps backwards-compatible optional tailnetName.
    let ts_json = br#"{"BackendState":"Running","CurrentTailnet":{"Name":"work.ts.net"},"Self":{"ID":"self-1","DNSName":"me.work.ts.net.","CapMap":{"https":{}}},"Peer":{}}"#;
    let status = parse_tailscale_status_json(ts_json).unwrap();
    rt.block_on(async {
        let err = TailscaleWssTransport::connect_with_verified_status(
            "wss://gpu.work.ts.net/sage/v1/ws",
            "tok",
            &status,
            Some("other.ts.net"),
            &tls,
        )
        .await
        .err()
        .expect("mismatched pinned tailnet must fail closed");
        assert!(matches!(
            err,
            TransportError::Tailscale {
                kind: TailscaleCliError::PermissionDenied
            }
        ));
    });
    let host_id = HostInstanceId::new();
    let legacy_json = serde_json::json!({
        "hostId": host_id,
        "wssUrl": "wss://gpu.work.ts.net",
        "hostName": "gpu",
        "os": RemoteOsKind::Linux,
        "arch": RemoteArch::X86_64,
        "token": "secret"
    });
    let legacy: PairedHostCredential = serde_json::from_value(legacy_json).unwrap();
    assert_eq!(legacy.tailnet_name, None);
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
fn socks_proxy_enforces_loopback_scoping_distinct_port_cap_8_and_joinset_abort() {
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
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                });
            }
        });

        let direct_echo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let direct_echo_port = direct_echo_listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = direct_echo_listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0_u8; 32];
                    if let Ok(n) = s.read(&mut buf).await {
                        let _ = s.write_all(b"direct:").await;
                        let _ = s.write_all(&buf[..n]).await;
                    }
                });
            }
        });

        struct DirectMockDialer {
            echo_port: u16,
            calls: AtomicUsize,
        }
        impl sage_remote_transport::socks_proxy::DirectPublicDialer for DirectMockDialer {
            fn dial_public(
                &self,
                _target: sage_remote_transport::socks_proxy::DirectTarget,
            ) -> Pin<Box<dyn Future<Output = Result<BoxedTunnelStream, TransportError>> + Send + '_>>
            {
                self.calls.fetch_add(1, Ordering::Relaxed);
                let p = self.echo_port;
                Box::pin(async move {
                    let stream = TcpStream::connect(("127.0.0.1", p)).await?;
                    Ok(Box::new(stream) as BoxedTunnelStream)
                })
            }
        }

        let dialer = Arc::new(EchoTunnelDialer {
            echo_port,
            calls: AtomicUsize::new(0),
        });
        let direct = Arc::new(DirectMockDialer {
            echo_port: direct_echo_port,
            calls: AtomicUsize::new(0),
        });
        let proxy =
            LocalSocks5Proxy::bind_with_direct_dialer(dialer.clone(), direct.clone())
                .await
                .unwrap();

        // Forbidden link-local, unspecified, and non-127.0.0.1 loopback targets are refused.
        for (atyp, host) in [
            (0x01_u8, &[169_u8, 254, 169, 254][..]),
            (0x01, &[0, 0, 0, 0][..]),
            (0x01, &[127, 0, 0, 2][..]),
            (
                0x04,
                &[0xfe, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1][..],
            ),
        ] {
            let (rep, _) = socks_connect_attempt(proxy.addr(), atyp, host, 80).await;
            assert_eq!(rep, 0x02);
        }
        assert_eq!(dialer.calls.load(Ordering::Relaxed), 0);
        assert_eq!(direct.calls.load(Ordering::Relaxed), 0);

        // Public hosts route directly from this machine and never invoke the remote loopback tunnel.
        for (atyp, host) in [(0x03_u8, &b"example.com"[..]), (0x01, &[93_u8, 184, 216, 34][..])] {
            let (rep, stream) = socks_connect_attempt(proxy.addr(), atyp, host, 443).await;
            assert_eq!(rep, 0x00);
            let mut s = stream.unwrap();
            s.write_all(b"hi").await.unwrap();
            let mut out = [0_u8; 9];
            s.read_exact(&mut out).await.unwrap();
            assert_eq!(&out, b"direct:hi");
        }
        assert_eq!(direct.calls.load(Ordering::Relaxed), 2);
        assert_eq!(dialer.calls.load(Ordering::Relaxed), 0);

        // Multiple keep-alive sockets to the same target port count as 1 distinct target.
        let mut active_streams = Vec::new();
        for i in 0..10_usize {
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
        assert_eq!(proxy.active_count(), 1);
        assert_eq!(proxy.active_connections(), 10);

        // Distinct target ports cap at 8 (3000 + 3001..=3007); 9th distinct port is refused.
        for port in 3001..3008_u16 {
            let (rep, stream) = socks_connect_attempt(proxy.addr(), 0x03, b"localhost", port).await;
            assert_eq!(rep, 0x00);
            active_streams.push(stream.unwrap());
        }
        assert_eq!(proxy.active_count(), 8);
        let (overflow_rep, _) = socks_connect_attempt(proxy.addr(), 0x03, b"localhost", 3008).await;
        assert_ne!(overflow_rep, 0x00);

        // Dropping proxy aborts tracked JoinSet connection tasks immediately.
        let mut probe = active_streams.pop().unwrap();
        drop(proxy);
        let mut eof_buf = [0_u8; 8];
        let closed = tokio::time::timeout(
            std::time::Duration::from_millis(500),
            probe.read(&mut eof_buf),
        )
        .await
        .expect("proxy drop must abort active SOCKS connection tasks");
        assert!(matches!(closed, Ok(0) | Err(_)));
        drop(active_streams);
    });
}

#[test]
fn stdin_install_script_preserves_multimegabyte_payload_with_sh_and_dash_and_reports_oversized() {
    use sage_remote_transport::bootstrap::{
        ensure_remote_binary, remote_stdin_install_script, sha256_hex,
    };
    use sage_remote_transport::ssh_transport::posix_single_quote;

    // 1. posix_single_quote escapes embedded single quotes safely for `sh -c`.
    assert_eq!(posix_single_quote("echo 'hi'"), "'echo '\\''hi'\\'''");

    // 2. Provider errors (e.g. >64 MB binary) surface explicitly instead of "not found".
    let rt = Builder::new_current_thread().enable_all().build().unwrap();
    rt.block_on(async {
        let exec = MockScriptExec {
            probe_stdout: "Linux\nx86_64\nBIN=/home/u/.sage/bin/sage-host-0.1.0\nVER=\n".into(),
            fail_download_with_tamper: false,
            downloads_attempted: AtomicUsize::new(0),
            upload_error: Mutex::default(),
        };
        let err = ensure_remote_binary(
            &exec,
            "0.1.0",
            None,
            |_, _| Err("Found sage-host binary, exceeds the 64 MB upload limit".into()),
            &mut |_| {},
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("64 MB upload limit"),
            "unexpected error: {err}"
        );
    });

    // 3. Real `sh -c` (and `dash -c` when available) must preserve a 3.5 MB binary on stdin.
    let helper =
        b"#!/bin/sh\necho \"$@\" >> \"$HOME/asked\"\n[ ! -e \"$HOME/busy\" ] || exit 43\nexit 0\n";
    let noise = (0..3_500_000_usize).map(|i| ((i.wrapping_mul(31) ^ (i >> 7)) & 0xff) as u8);
    let payload: Vec<u8> = helper.iter().copied().chain(noise).collect();
    let expected_hex = sha256_hex(&payload);
    let script = remote_stdin_install_script("0.9.9-dash", &expected_hex).expect("install script");

    let mut shells: Vec<&str> = Vec::new();
    #[cfg(unix)]
    {
        if Path::new("/bin/dash").exists() {
            shells.push("/bin/dash");
        }
        shells.push("/bin/sh");
    }
    #[cfg(windows)]
    {
        if std::process::Command::new("sh")
            .arg("-c")
            .arg("command -v sha256sum >/dev/null 2>&1")
            .status()
            .is_ok_and(|s| s.success())
        {
            shells.push("sh");
        }
    }

    for shell in shells {
        let home = std::env::temp_dir().join(format!("sage-dash-install-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&home).unwrap();
        let mut child = std::process::Command::new(shell)
            .arg("-c")
            .arg(&script)
            .env("HOME", &home)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap_or_else(|e| panic!("spawn {shell}: {e}"));
        let mut stdin = child.stdin.take().unwrap();
        let data = payload.clone();
        let writer = std::thread::spawn(move || {
            use std::io::Write as _;
            stdin.write_all(&data).unwrap();
            stdin.flush().unwrap();
        });
        let output = child.wait_with_output().unwrap();
        writer.join().unwrap();
        assert!(
            output.status.success(),
            "{shell} -c failed (status={:?}): stderr={}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        let installed = home.join(".sage").join("bin").join("sage-host-0.9.9-dash");
        let got = std::fs::read(&installed).expect("installed binary must exist");
        assert_eq!(got.len(), payload.len(), "{shell} truncated payload");
        assert_eq!(sha256_hex(&got), expected_hex, "{shell} sha256 mismatch");

        // A helper that is in use stays in place.
        let busy = "#!/bin/sh\nin use";
        std::fs::write(&installed, busy).unwrap();
        #[cfg(unix)]
        std::fs::set_permissions(
            &installed,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        std::fs::write(home.join("busy"), "").unwrap();
        let mut child = std::process::Command::new(shell)
            .args(["-c", &script])
            .env("HOME", &home)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), &payload).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(43), "{shell}");
        assert_eq!(std::fs::read_to_string(&installed).unwrap(), busy);
        assert_eq!(
            std::fs::read_to_string(home.join("asked")).unwrap(),
            "--make-way\n--make-way --new-build\n"
        );
        let _ = std::fs::remove_dir_all(&home);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn one_sign_in_checks_installs_and_becomes_the_helper() {
    use sage_remote_transport::bootstrap::sha256_hex;
    use sage_remote_transport::ssh_shell::{OpenedShell, SshShell};

    let home = std::env::temp_dir().join(format!("sage-one-shell-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&home).unwrap();
    let limit = std::time::Duration::from_secs(20);
    let (notice_tx, mut notices) = tokio::sync::mpsc::channel(4);
    let open = async |script: &str| {
        let mut ssh = tokio::process::Command::new("sh");
        ssh.args(["-c", script]).env("HOME", &home);
        SshShell::open(ssh, None, Some(notice_tx.clone()), None, limit).await
    };
    let helper = b"#!/bin/sh\n[ \"$1\" = --make-way ] && exit 0\necho https://login.tailscale.com/a/later >&2; sleep 0.2\necho \"$1\"; exec cat\n";
    let bytes = [&helper[..], b"exit\n", &[0, 255, b'\n'].repeat(500_000)].concat();
    let file = home.join("helper");
    std::fs::write(&file, &bytes).unwrap();

    let signs_in = "echo https://login.tailscale.com/a/now >&2; sleep 0.2; echo Welcome; echo in >> \"$HOME/signed\"; exec sh -s";
    let Ok(OpenedShell::Ready(shell)) = open(signs_in).await else {
        panic!("a shell answers");
    };
    let sha256_hex = sha256_hex(&bytes);
    let find = move |_, _| {
        Ok(LocalHelper {
            path: file,
            sha256_hex,
        })
    };
    let installed = ensure_remote_binary(&*shell, "0.1.0", None, find, &mut |_| {}).await;
    let path = installed.unwrap().remote_path;
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    let proxy = shell.become_proxy(&format!("'{path}' --stdio-proxy")).await;
    let proxy = proxy.unwrap().unwrap();
    let (mut stdout, mut stdin, guard) = proxy.split();
    stdin.write_all(b"\0ping\n").await.unwrap();
    let mut said = [0; 20];
    stdout.read_exact(&mut said).await.unwrap();
    assert_eq!(&said, b"--stdio-proxy\n\0ping\n");
    let link = notices.try_recv().unwrap();
    assert_eq!(link, "https://login.tailscale.com/a/now");
    notices.try_recv().unwrap_err();
    assert!(shell.become_proxy("true").await.unwrap().is_none());
    assert_eq!(std::fs::read(home.join("signed")).unwrap(), b"in\n");

    let no_shell = open("echo \"'sh' is not recognized\" >&2; exit 1").await;
    assert!(matches!(no_shell, Ok(OpenedShell::NotFound(_))));
    let refused = open("echo 'Permission denied (publickey).' >&2; exit 255").await;
    assert!(refused.is_err());
    drop(guard);
    let _ = std::fs::remove_dir_all(&home);
}

#[test]
fn a_tailnet_port_of_another_app_is_never_taken_over() {
    let web = |port: u16, handlers: &str| {
        format!(
            r#"{{"TCP":{{"{port}":{{"HTTPS":true}}}},"Web":{{"box.ts.net:{port}":{{"Handlers":{handlers}}}}}}}"#
        )
    };
    let root = |proxy: &str| web(443, &format!(r#"{{"/":{{"Proxy":"{proxy}"}}}}"#));
    let ours = root("http://127.0.0.1:5000");
    let funnel = ours.replacen('{', r#"{"AllowFunnel":{"box.ts.net:443":true},"#, 1);
    let cases = [
        ("{}".to_owned(), RouteHolder::Nobody),
        (web(8443, r#"{"/":{"Text":"hi"}}"#), RouteHolder::Nobody),
        (ours.clone(), RouteHolder::Ours),
        (
            root("http://localhost:6000"),
            RouteHolder::LoopbackPort(6000),
        ),
        (root("http://10.0.0.2:5000"), RouteHolder::AnotherApp),
        (
            web(
                443,
                r#"{"/":{"Proxy":"http://127.0.0.1:5000"},"/a":{"Text":"hi"}}"#,
            ),
            RouteHolder::AnotherApp,
        ),
        (
            r#"{"TCP":{"443":{"TCPForward":"127.0.0.1:22"}}}"#.to_owned(),
            RouteHolder::AnotherApp,
        ),
        (
            format!(r#"{{"Foreground":{{"session":{ours}}}}}"#),
            RouteHolder::AnotherApp,
        ),
        (funnel, RouteHolder::AnotherApp),
    ];
    for (status, holder) in cases {
        let read = parse_route_holder(status.as_bytes(), 443, 5000).unwrap();
        assert_eq!(read, holder, "{status}");
    }
}
