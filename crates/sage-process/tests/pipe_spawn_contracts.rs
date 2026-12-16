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

fn read_eof_within(mut file: std::fs::File, timeout: std::time::Duration) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut sink = Vec::new();
        let ok = std::io::Read::read_to_end(&mut file, &mut sink).is_ok();
        let _ = tx.send(ok);
    });
    rx.recv_timeout(timeout).unwrap_or(false)
}

fn run_fd34_race(use_lock: bool, iterations: usize, timeout: std::time::Duration) -> usize {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let cmd = PathBuf::from(r"C:\Windows\System32\cmd.exe");
    let stop = Arc::new(AtomicBool::new(false));
    let mut spawners = Vec::new();
    // Keep ALL spawned children alive for the whole loop (zero rotation/early kills) so any child
    // that inherits fd 4 holds it open past `timeout` and is guaranteed to be observed.
    for _ in 0..2 {
        let stop_bg = Arc::clone(&stop);
        let cmd_bg = cmd.clone();
        spawners.push(std::thread::spawn(move || {
            let mut children: Vec<std::process::Child> = Vec::new();
            while !stop_bg.load(Ordering::Relaxed) && children.len() < 80 {
                let mut c = std::process::Command::new(&cmd_bg);
                c.args(["/c", "more"])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                let res = if use_lock {
                    sage_process::spawn::spawn_std(&mut c)
                } else {
                    c.spawn()
                };
                if let Ok(ch) = res {
                    children.push(ch);
                }
            }
            children
        }));
    }
    let mut leaks = 0usize;
    for _ in 0..iterations {
        let args = vec!["/c".to_owned(), "exit 0".to_owned()];
        let (mut proc, to_child, from_child) =
            spawn_with_fd34_pipes(&cmd, &args, 8).expect("spawn piped cmd.exe");
        drop(to_child);
        if !read_eof_within(from_child, timeout) {
            leaks += 1;
        }
        proc.terminate();
        if !use_lock && leaks > 0 {
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    for h in spawners {
        for mut ch in h.join().expect("spawner thread") {
            let _ = ch.kill();
            let _ = ch.wait();
        }
    }
    leaks
}

#[test]
fn concurrent_child_spawns_do_not_inherit_fd34_pipe_handles() {
    use std::time::Duration;
    // P2-2: Rust's `std::process::Command::spawn` on Windows calls `CreateProcessW(bInheritHandles=TRUE)`
    // without a handle list, so an unlocked concurrent spawn races with `spawn_with_fd34_pipes`'s
    // `set_inheritable` + `CreateProcessW` window and inherits fd 4.
    // Phase 1 proves this test catches real leaks when `PIPE_SPAWN_LOCK` is bypassed.
    let unlocked_leaks = run_fd34_race(false, 40, Duration::from_millis(500));
    assert!(
        unlocked_leaks >= 1,
        "P2-2: unlocked std::process::Command::spawn must leak fd 4 at least once in 40 runs so the test has real discriminating power"
    );
    // Phase 2 proves `sage_process::spawn::spawn_std` (which holds `PIPE_SPAWN_LOCK`) never leaks.
    let locked_leaks = run_fd34_race(true, 40, Duration::from_millis(500));
    assert_eq!(
        locked_leaks, 0,
        "P2-2: locked spawn_std must leak fd 4 zero times across 40 concurrent piped spawns"
    );
}
