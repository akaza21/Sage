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
fn concurrent_child_spawns_do_not_inherit_fd34_pipe_handles() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::{Duration, Instant};

    let cmd = PathBuf::from(r"C:\Windows\System32\cmd.exe");
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let cmd_bg = cmd.clone();
    // P2-5: spawn independent non-piped children concurrently across multiple piped spawns so any
    // leaked inheritable fd 4 handle held by a concurrent child blocks `read_to_end` on `from_child`.
    let spawner = std::thread::spawn(move || {
        let mut children = Vec::new();
        while !stop_bg.load(Ordering::Relaxed) {
            // P2-4: `cmd /c more` with piped stdin blocks reliably until stdin closes (unlike
            // `timeout`, which exits immediately when non-console), proving live concurrent children
            // do not inherit fd 4 handles.
            if let Ok(ch) = sage_process::pipe_spawn::with_spawn_lock(|| {
                std::process::Command::new(&cmd_bg)
                    .args(["/c", "more"])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
            }) {
                children.push(ch);
                if children.len() >= 6 {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        children
    });
    for _ in 0..4 {
        let args = vec!["/c".to_owned(), "exit 0".to_owned()];
        let (mut proc, to_child, mut from_child) =
            spawn_with_fd34_pipes(&cmd, &args, 8).expect("spawn piped cmd.exe");
        drop(to_child);
        let started = Instant::now();
        let mut sink = Vec::new();
        std::io::Read::read_to_end(&mut from_child, &mut sink).expect("read EOF");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "P2-5: concurrent non-piped child must not hold fd 4 open ({:?})",
            started.elapsed()
        );
        proc.terminate();
    }
    stop.store(true, Ordering::Relaxed);
    for mut ch in spawner.join().expect("spawner thread") {
        let _ = ch.kill();
        let _ = ch.wait();
    }
}
