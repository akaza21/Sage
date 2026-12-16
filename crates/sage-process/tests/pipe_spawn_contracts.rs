#![cfg(windows)]

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use sage_process::pipe_spawn::spawn_with_fd34_pipes;

#[test]
fn fd34_pipe_spawn_talks_cdp_to_real_chromium_without_debug_port_file() {
    let chrome = [
        r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
        r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.is_file())
    .expect("Y12: Chrome or Edge binary must be installed to verify real fd 3/4 pipe launch");
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let profile = std::env::temp_dir().join(format!("sage-pipe-probe-{nanos}"));
    std::fs::create_dir_all(&profile).expect("create temp profile");

    // Y12: launch without `--no-sandbox` using production-shaped headless pipe flags.
    let args = vec![
        "--headless=new".to_owned(),
        "--disable-gpu".to_owned(),
        "--no-first-run".to_owned(),
        "--no-default-browser-check".to_owned(),
        "--disable-background-networking".to_owned(),
        "--disable-features=PasswordManager,AutofillServerCommunication".to_owned(),
        "--remote-debugging-pipe".to_owned(),
        format!("--user-data-dir={}", profile.display()),
        "about:blank".to_owned(),
    ];
    let (mut proc, mut to_child, from_child) =
        spawn_with_fd34_pipes(&chrome, &args, 64).expect("spawn chrome with fd 3/4 pipes");

    let req = br#"{"id":1,"method":"Browser.getVersion","params":{}}"#;
    to_child.write_all(req).expect("write req");
    to_child.write_all(&[0u8]).expect("write nul");
    to_child.flush().expect("flush");

    let mut reader = BufReader::new(from_child);
    let mut buf = Vec::new();
    let n = reader.read_until(0u8, &mut buf).expect("read cdp response");
    assert!(
        n > 0,
        "Chromium must reply on fd 4 over --remote-debugging-pipe"
    );
    if buf.last() == Some(&0u8) {
        buf.pop();
    }
    let reply = String::from_utf8_lossy(&buf);
    assert!(
        reply.contains("\"id\":1") && reply.contains("protocolVersion"),
        "expected Browser.getVersion JSON reply over fd 4, got: {reply}"
    );
    assert!(
        !profile.join("DevToolsActivePort").exists(),
        "pipe transport must never create DevToolsActivePort"
    );
    let pids = proc.member_pids();
    assert!(
        pids.contains(&proc.pid()),
        "PipedProcess::member_pids must include root Chromium PID ({pids:?})"
    );
    let out = std::process::Command::new("netstat")
        .args(["-ano", "-p", "TCP"])
        .output()
        .expect("Y12: netstat must run to prove zero listening CDP ports");
    assert!(out.status.success(), "netstat exited non-zero");
    let table = String::from_utf8_lossy(&out.stdout);
    for line in table.lines().filter(|l| l.contains("LISTENING")) {
        if let Some(pid) = line
            .split_whitespace()
            .last()
            .and_then(|s| s.parse::<u32>().ok())
        {
            assert!(
                !pids.contains(&pid),
                "W1: Chromium pipe process (pid={pid}) must not listen on any TCP port: {line}"
            );
        }
    }
    proc.terminate();
    let _ = std::fs::remove_dir_all(&profile);
}

#[test]
fn later_child_spawn_does_not_inherit_fd34_pipe_handles() {
    let cmd = PathBuf::from(r"C:\Windows\System32\cmd.exe");
    let args = vec!["/c".to_owned(), "exit 0".to_owned()];
    let (mut proc, to_child, mut from_child) =
        spawn_with_fd34_pipes(&cmd, &args, 8).expect("spawn piped cmd.exe");
    // Spawn a second independent child while the first piped child is active/exiting;
    // when the first child exits, parent `from_child` must hit EOF immediately (proving the
    // second child did not inherit `child_write` / fd 4 and keep the pipe open).
    let mut later = std::process::Command::new(&cmd)
        .args(["/c", "ping -n 3 127.0.0.1 >nul"])
        .spawn()
        .expect("spawn later child");
    drop(to_child);
    let mut sink = Vec::new();
    let read_res = std::io::Read::read_to_end(&mut from_child, &mut sink);
    assert!(
        read_res.is_ok(),
        "BB15: from_child must hit EOF once piped child exits, not hang on leaked handle in later child"
    );
    let _ = later.kill();
    let _ = later.wait();
    proc.terminate();
}
