#![cfg(windows)]

use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use sage_process::spawn::spawn_suspended_std;

const LAUNCHER: &str = "SAGE_TEST_LAUNCHES_AND_EXITS";

#[test]
fn a_child_that_was_never_resumed_ends_with_the_process_that_started_it() {
    if std::env::var_os(LAUNCHER).is_some() {
        spawn_suspended_std(
            Command::new("cmd")
                .args(["/c", "exit"])
                .stdout(Stdio::inherit()),
        )
        .unwrap();
        std::process::exit(0);
    }
    let mut launcher = Command::new(std::env::current_exe().unwrap());
    launcher
        .args([
            "--exact",
            "a_child_that_was_never_resumed_ends_with_the_process_that_started_it",
            "--nocapture",
        ])
        .env(LAUNCHER, "1");
    let (ended, wait) = mpsc::channel();
    std::thread::spawn(move || ended.send(launcher.output().unwrap().status.success()));
    assert_eq!(
        wait.recv_timeout(Duration::from_secs(30)),
        Ok(true),
        "the paused child still holds the output of the process that started it"
    );
}
