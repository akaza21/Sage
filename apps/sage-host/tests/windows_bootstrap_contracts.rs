//! The scripts that put the helper on a Windows computer, run by the shells its SSH server can use.
#![cfg(windows)]

use std::io::Write as _;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use sage_host::ipc::{connect_local, read_wire_frame, write_wire_frame};
use sage_host_protocol::codec::FramePartAssembler;
use sage_host_protocol::frame::{ClientCapabilities, PROTOCOL_VERSION, RpcLane, WireFrame};
use sage_host_protocol::rpc::{HostRequest, HostResponse, TerminalOpRequest, TerminalOpResponse};
use sage_remote_transport::bootstrap::{parse_remote_probe, sha256_hex};
use sage_remote_transport::bootstrap_windows::{
    as_powershell_input, powershell_command, reported_exit_code, windows_install_script,
    windows_probe_script,
};

const VERSION: &str = env!("CARGO_PKG_VERSION");

struct Computer {
    home: PathBuf,
}

impl Computer {
    fn profile(&self) -> PathBuf {
        self.home.join("AppData").join("Sage").join("profile")
    }

    fn stop_helper(&self) -> bool {
        let mut stop = Command::new(env!("CARGO_BIN_EXE_sage-host"));
        stop.args(["--stop", "--force", "--profile-dir"])
            .arg(self.profile());
        stop.status().is_ok_and(|status| status.success())
    }

    fn login(&self, command: &str) -> Command {
        let mut shell = Command::new("cmd.exe");
        shell
            .raw_arg(format!("/d /c \"{command}\""))
            .env("USERPROFILE", &self.home)
            .env("APPDATA", self.home.join("AppData"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        shell
    }

    fn run(&self, script: &str, input: &[u8]) -> (Option<i32>, String) {
        let mut child = self.login(&powershell_command(script)).spawn().unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let output = child.wait_with_output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(reported_exit_code(&stdout), output.status.code());
        (output.status.code(), format!("{stdout}{stderr}"))
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        self.stop_helper();
        let _ = std::fs::remove_dir_all(&self.home);
    }
}

async fn ctrl_c_ends_the_program_in_a_terminal(profile: &Path) {
    let mut stream = connect_local(profile).await.unwrap();
    let mut parts = FramePartAssembler::default();
    let hello = WireFrame::Hello {
        protocol_version: PROTOCOL_VERSION,
        client_id: "terminal".into(),
        client_version: VERSION.into(),
        client_capabilities: ClientCapabilities::default(),
        last_event_log_id: None,
        last_event_seq: 0,
        auth_proof: None,
    };
    write_wire_frame(&mut stream, &hello, false).await.unwrap();
    let ask = |req_id, request| WireFrame::RpcRequest {
        req_id,
        lane: RpcLane::Control,
        payload: HostRequest::TerminalOp(request),
    };
    let open = TerminalOpRequest::Open {
        project_id: String::new(),
        cwd: None,
        cols: 80,
        rows: 24,
        initial_command: None,
    };
    write_wire_frame(&mut stream, &ask(1, open), false)
        .await
        .unwrap();
    let mut keys = vec![(">", "\x03"), ("TTL=", "ping -n 60 127.0.0.1\r")];
    let mut waits_for = ">";
    let mut terminal = 0;
    let mut shown = String::new();
    let watch = async {
        while let Some(frame) = read_wire_frame(&mut stream, &mut parts).await.unwrap() {
            match frame {
                WireFrame::RpcResponse {
                    result: Ok(HostResponse::TerminalOp(TerminalOpResponse::Opened { handle, .. })),
                    ..
                } => terminal = handle,
                WireFrame::TerminalData { chunk, .. } => {
                    shown.push_str(&String::from_utf8_lossy(&chunk));
                }
                _ => {}
            }
            if terminal == 0 || !shown.contains(waits_for) {
                continue;
            }
            let Some((next, typed)) = keys.pop() else {
                return;
            };
            let write = TerminalOpRequest::Write {
                handle: terminal,
                data: typed.as_bytes().to_vec(),
            };
            write_wire_frame(&mut stream, &ask(2, write), false)
                .await
                .unwrap();
            (waits_for, shown) = (next, String::new());
        }
        panic!("the connection ended");
    };
    let in_time = tokio::time::timeout(Duration::from_secs(40), watch).await;
    assert!(in_time.is_ok(), "no {waits_for} in {shown}");
}

#[test]
fn the_helper_is_installed_started_and_kept_on_a_windows_computer() {
    let home = std::env::temp_dir().join(format!("sage home's {}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(home.join("AppData")).unwrap();
    let computer = Computer { home };
    let helper = std::fs::read(env!("CARGO_BIN_EXE_sage-host")).unwrap();
    let upload = as_powershell_input(&helper);
    let probe = || {
        let (code, answer) = computer.run(&windows_probe_script(VERSION).unwrap(), &[]);
        assert_eq!(code, Some(0), "{answer}");
        parse_remote_probe(&answer, VERSION).unwrap()
    };
    assert!(!probe().installed_version_matches);

    let tampered = windows_install_script(VERSION, &"0".repeat(64)).unwrap();
    assert_eq!(computer.run(&tampered, &upload).0, Some(42));
    let install = windows_install_script(VERSION, &sha256_hex(&helper)).unwrap();
    let (code, answer) = computer.run(&install, &upload);
    assert_eq!(code, Some(0), "{answer}");
    let found = probe();
    assert!(found.installed_version_matches && found.in_the_way.is_none());
    assert_eq!(found.installed_sha256, sha256_hex(&helper));

    let start = format!("{} --stdio-proxy", found.binary_path);
    let mut proxy = computer.login(&start).spawn().unwrap();
    let profile = computer.profile();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        while connect_local(&profile).await.is_err() {
            assert!(proxy.try_wait().unwrap().is_none(), "the proxy ended");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    drop(proxy.stdin.take());
    let ended = proxy.wait_with_output().unwrap();
    assert!(ended.status.success(), "{:?}", ended.stderr);
    runtime.block_on(ctrl_c_ends_the_program_in_a_terminal(&profile));
    assert!(computer.stop_helper());
    let (code, answer) = computer.run(&install, &upload);
    assert_eq!(code, Some(0), "{answer}");

    let installed = format!(".sage/bin/sage-host-{VERSION}.exe");
    std::fs::write(computer.home.join(installed), b"damaged").unwrap();
    assert!(!probe().installed_version_matches);
    assert_eq!(computer.run(&install, &upload).0, Some(0));
}
