//! The scripts that put the helper on a Windows computer, run by the shells its SSH server can use.
#![cfg(windows)]

use std::io::Write as _;
use std::os::windows::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use sage_host::ipc::connect_local;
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
    let profile = computer.home.join("AppData").join("Sage").join("profile");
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
    runtime.block_on(connect_local(&profile)).unwrap();
    let mut stop = Command::new(env!("CARGO_BIN_EXE_sage-host"));
    stop.args(["--stop", "--profile-dir"]).arg(&profile);
    assert!(stop.status().unwrap().success());
    let (code, answer) = computer.run(&install, &upload);
    assert_eq!(code, Some(0), "{answer}");

    let installed = format!(".sage/bin/sage-host-{VERSION}.exe");
    std::fs::write(computer.home.join(installed), b"damaged").unwrap();
    assert!(!probe().installed_version_matches);
    assert_eq!(computer.run(&install, &upload).0, Some(0));
    let _ = std::fs::remove_dir_all(&computer.home);
}
