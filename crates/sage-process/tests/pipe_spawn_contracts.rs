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
    let mut netstat = std::process::Command::new("netstat");
    netstat
        .args(["-ano", "-p", "TCP"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let out = sage_process::spawn::spawn_std(&mut netstat)
        .expect("Y12: netstat must spawn while no other launch runs")
        .wait_with_output()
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

// Deliberately terminates the piped child's Job so any remaining fd 4 writer must be outside it.
fn terminate_and_await_piped_exit(proc: &mut sage_process::pipe_spawn::PipedProcess) {
    proc.terminate();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while proc.is_alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        !proc.is_alive(),
        "piped child pid={} must exit before measuring fd 4 EOF",
        proc.pid()
    );
}

fn run_fd34_race(
    use_lock: bool,
    iterations: usize,
    timeout: std::time::Duration,
) -> (usize, usize, Option<usize>) {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    let cmd = PathBuf::from(r"C:\Windows\System32\cmd.exe");
    let stop = Arc::new(AtomicBool::new(false));
    let loop_started = Arc::new(AtomicBool::new(false));
    let overlap_spawns = Arc::new(AtomicUsize::new(0));
    let mut spawners = Vec::new();
    for _ in 0..2 {
        let stop_bg = Arc::clone(&stop);
        let started_bg = Arc::clone(&loop_started);
        let overlap_bg = Arc::clone(&overlap_spawns);
        let cmd_bg = cmd.clone();
        spawners.push(std::thread::spawn(move || {
            let mut children: Vec<std::process::Child> = Vec::new();
            while !stop_bg.load(Ordering::Relaxed) {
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
                    if started_bg.load(Ordering::Acquire) {
                        overlap_bg.fetch_add(1, Ordering::Relaxed);
                    }
                    children.push(ch);
                    if children.len() > 160 {
                        let mut oldest = children.remove(0);
                        let _ = oldest.kill();
                        let _ = oldest.wait();
                    }
                }
            }
            children
        }));
    }
    loop_started.store(true, Ordering::Release);
    let mut leaks = 0usize;
    let mut first_leak_iter = None;
    for iter in 0..iterations {
        let args = vec!["/c".to_owned(), "exit 0".to_owned()];
        let (mut proc, to_child, from_child) =
            spawn_with_fd34_pipes(&cmd, &args, 8).expect("spawn piped cmd.exe");
        drop(to_child);
        terminate_and_await_piped_exit(&mut proc);
        if !read_eof_within(from_child, timeout) {
            first_leak_iter.get_or_insert(iter);
            leaks += 1;
        }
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
    (
        leaks,
        overlap_spawns.load(Ordering::Relaxed),
        first_leak_iter,
    )
}

#[test]
fn concurrent_child_spawns_do_not_inherit_fd34_pipe_handles() {
    use std::time::Duration;
    let (unlocked_leaks, unlocked_overlap, unlocked_first_iter) =
        run_fd34_race(false, 40, Duration::from_millis(800));
    assert!(
        unlocked_leaks >= 1,
        "P2-2: unlocked std::process::Command::spawn must leak fd 4 at least once in 40 runs (overlap={unlocked_overlap})"
    );
    let (locked_leaks, locked_overlap, _) = run_fd34_race(true, 40, Duration::from_secs(2));
    eprintln!(
        "P3-13 fd34 race: unlocked_leaks={unlocked_leaks} (first_iter={unlocked_first_iter:?}, overlap={unlocked_overlap}), locked_leaks={locked_leaks} (overlap={locked_overlap})"
    );
    assert!(
        locked_overlap >= 10,
        "P3-13: background spawners must overlap with locked loop (got {locked_overlap})"
    );
    assert_eq!(
        locked_leaks, 0,
        "P2-2: locked spawn_std must leak fd 4 zero times across 40 concurrent piped spawns"
    );
}
