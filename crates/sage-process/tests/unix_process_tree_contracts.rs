#![cfg(unix)]
//! Black-box Unix contracts for `ProcessTree` reap safety (`MP-1`) and graceful
//! `ProcessGroup` termination (`MP-3`).

use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt as _;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sage_process::process_group::{ProcessGroup, isolate};
use sage_process::process_tree::ProcessTree;

fn alive(pid: libc::pid_t) -> bool {
    // SAFETY: signal 0 only probes process existence.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[test]
fn unix_process_tree_refuses_signalling_after_mark_root_reaped() {
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut cmd = tokio::process::Command::new("/bin/sleep");
        cmd.arg("30");
        let mut leader = sage_process::spawn::spawn_suspended_tokio(&mut cmd).unwrap();
        let pgid = libc::pid_t::try_from(leader.id().unwrap()).unwrap();
        let mut peer = Command::new("/bin/sleep")
            .arg("30")
            .process_group(pgid)
            .spawn()
            .unwrap();
        let tree = ProcessTree::contain(&leader).unwrap();
        let _ = leader.start_kill();
        let _ = leader.wait().await;
        tree.mark_root_reaped();
        assert!(!tree.terminate(), "reaped tree must never call killpg");
        assert!(peer.try_wait().unwrap().is_none(), "peer must stay alive");
        let _ = peer.kill();
        let _ = peer.wait();
    });
}

#[test]
fn unix_process_group_graceful_stop_exits_early_and_escalates_on_trap() {
    let mut coop = Command::new("/bin/sleep");
    coop.arg("30");
    isolate(&mut coop);
    let mut coop_leader = coop.spawn().unwrap();
    let started = Instant::now();
    assert!(
        ProcessGroup::led_by(coop_leader.id())
            .unwrap()
            .terminate_gracefully(Duration::from_millis(600))
    );
    assert!(started.elapsed() < Duration::from_millis(250));
    let _ = coop_leader.wait();

    let mut trapped = Command::new("/bin/sh");
    trapped
        .args(["-c", "trap '' TERM; sleep 30 & echo $!; wait"])
        .stdout(Stdio::piped());
    isolate(&mut trapped);
    let mut leader = trapped.spawn().unwrap();
    let mut line = String::new();
    BufReader::new(leader.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let desc: libc::pid_t = line.trim().parse().unwrap();
    assert!(
        alive(desc)
            && ProcessGroup::led_by(leader.id())
                .unwrap()
                .terminate_gracefully(Duration::from_millis(50))
    );
    let _ = leader.wait();
    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(desc) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!alive(desc), "trapped descendant survived SIGKILL");
}

#[test]
fn unix_process_group_member_pids_tracks_tree_respects_cap_and_empties_on_reap() {
    let mut cmd = Command::new("/bin/sh");
    cmd.args([
        "-c",
        "sleep 30 & p1=$!; sleep 30 & p2=$!; echo $p1 $p2; wait",
    ])
    .stdout(Stdio::piped());
    isolate(&mut cmd);
    let mut leader = cmd.spawn().unwrap();
    let leader_pid = leader.id();
    let group = ProcessGroup::led_by(leader_pid).unwrap();

    let mut line = String::new();
    BufReader::new(leader.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let children: Vec<u32> = line
        .split_whitespace()
        .map(|s| s.parse().unwrap())
        .collect();
    assert_eq!(children.len(), 2);

    let members = group.member_pids(64);
    assert!(members.contains(&leader_pid) && children.iter().all(|c| members.contains(c)));
    assert!(group.member_pids(0).is_empty());
    assert_eq!(group.member_pids(1), [leader_pid]);
    let capped = group.member_pids(2);
    assert!(capped.len() == 2 && capped.contains(&leader_pid));

    assert!(group.terminate());
    let _ = leader.wait();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !group.member_pids(64).is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(group.member_pids(64).is_empty());
}
