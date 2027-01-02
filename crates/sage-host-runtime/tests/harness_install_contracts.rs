//! Black-box contracts for contained 1-click curated harness installation:
//! 1. Static curated lookup rejects unknown and `ObservationOnly` harness IDs without spawning,
//!    never accepting arbitrary command strings from clients.
//! 2. Cancelling an in-flight install reaps its process tree (including descendants) cleanly.

use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::time::{Duration, Instant};

use sage_host_protocol::rpc::{HostRequest, HostRpcError, SessionOpRequest};
use sage_host_runtime::harness_install::curated_install_plan;
use sage_host_runtime::{HostRunMode, LocalHostEngine};
use sage_test_support::TestTempDir;

static ENV_GUARD: Mutex<()> = Mutex::new(());

#[test]
fn static_curated_lookup_rejects_unknown_and_observation_only_harnesses() {
    let _guard = ENV_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    for supported in ["claude-code", "codex", "antigravity", "pi", "opencode"] {
        let plan = curated_install_plan(supported)
            .unwrap_or_else(|| panic!("curated harness '{supported}' must resolve to a plan"));
        assert_eq!(plan.harness_id, supported);
        assert!(!plan.args.is_empty());
        #[cfg(windows)]
        if matches!(supported, "codex" | "pi" | "opencode") {
            assert_eq!(plan.program, "npm.cmd");
        }
    }

    let profile = TestTempDir::new("sage-harness-install-reject");
    let engine = Arc::new(
        LocalHostEngine::open_in(profile.path().to_path_buf(), HostRunMode::InProcess).unwrap(),
    );
    let rejected = [
        "",
        "unknown-agent",
        "cursor-agent",
        "gemini-cli",
        "oh-my-pi",
        "codex; echo pwned",
        "$(whoami)",
    ];
    for harness_id in rejected {
        assert!(curated_install_plan(harness_id).is_none(), "{harness_id}");
        let err = engine
            .tokio_handle()
            .block_on(engine.dispatch(
                "test-client",
                HostRequest::SessionOp(SessionOpRequest::InstallHarness {
                    harness_id: harness_id.to_owned(),
                }),
            ))
            .expect_err("unsupported harness ID must be rejected");
        assert!(
            matches!(err, HostRpcError::InvalidRequest { .. }),
            "expected InvalidRequest for '{harness_id}', got {err:?}"
        );
    }
    engine.shutdown_blocking();
}

#[cfg(unix)]
#[test]
fn cancel_harness_install_reaps_process_tree_without_orphans() {
    use std::ffi::OsString;
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::{Command, Stdio};

    use sage_host_protocol::event::{HostEvent, WireHarnessInstallState};
    use sage_host_protocol::rpc::{HostResponse, SessionOpResponse};

    struct PathRestore(Option<OsString>);
    impl Drop for PathRestore {
        fn drop(&mut self) {
            // SAFETY: Serialized by `ENV_GUARD` across all tests in this integration binary.
            unsafe {
                match &self.0 {
                    Some(prev) => std::env::set_var("PATH", prev),
                    None => std::env::remove_var("PATH"),
                }
            }
        }
    }

    let _guard = ENV_GUARD.lock().unwrap_or_else(|e| e.into_inner());
    let temp = TestTempDir::new("sage-harness-install-cancel");
    let fake_bin = temp.join("bin");
    fs::create_dir_all(&fake_bin).unwrap();
    let pid_file = temp.join("child.pid");
    let npm_script = fake_bin.join("npm");
    fs::write(
        &npm_script,
        format!(
            "#!/bin/sh\nsleep 60 &\nchild=$!\necho \"$child\" > \"{}\"\necho \"installing codex...\"\nwait\n",
            pid_file.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&npm_script, fs::Permissions::from_mode(0o755)).unwrap();

    let prev_path = std::env::var_os("PATH");
    let mut joined = OsString::from(&fake_bin);
    if let Some(prev) = &prev_path {
        joined.push(":");
        joined.push(prev);
    }
    let _restore = PathRestore(prev_path);
    // SAFETY: Serialized by `ENV_GUARD` across all tests in this integration binary.
    unsafe { std::env::set_var("PATH", &joined) };

    let engine =
        Arc::new(LocalHostEngine::open_in(temp.join("profile"), HostRunMode::InProcess).unwrap());
    let mut events = engine.subscribe();
    let call = |op: SessionOpRequest| {
        let eng = Arc::clone(&engine);
        engine
            .tokio_handle()
            .block_on(eng.dispatch("test-client", HostRequest::SessionOp(op)))
    };

    let HostResponse::SessionOp(SessionOpResponse::HarnessInstallStarted(started)) =
        call(SessionOpRequest::InstallHarness {
            harness_id: "codex".into(),
        })
        .expect("start install")
    else {
        panic!("expected HarnessInstallStarted");
    };
    assert_eq!(started.harness_id, "codex");
    assert_eq!(started.state, WireHarnessInstallState::Running);

    let HostResponse::SessionOp(SessionOpResponse::HarnessInstallStarted(duplicate)) =
        call(SessionOpRequest::InstallHarness {
            harness_id: "codex".into(),
        })
        .expect("duplicate install returns active idempotently")
    else {
        panic!("expected HarnessInstallStarted");
    };
    assert_eq!(duplicate.install_id, started.install_id);

    let deadline = Instant::now() + Duration::from_secs(5);
    let child_pid = loop {
        if let Ok(raw) = fs::read_to_string(&pid_file)
            && let Ok(pid) = raw.trim().parse::<u32>()
        {
            break pid;
        }
        assert!(
            Instant::now() < deadline,
            "descendant pid file never appeared"
        );
        std::thread::sleep(Duration::from_millis(25));
    };

    call(SessionOpRequest::CancelHarnessInstall {
        install_id: started.install_id.clone(),
    })
    .expect("cancel install");

    let cancelled = engine.tokio_handle().block_on(async {
        let limit = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < limit {
            if let Ok(Ok(seq)) =
                tokio::time::timeout(Duration::from_millis(200), events.recv()).await
                && let HostEvent::HarnessInstallProgress(p) = seq.event
                && p.install_id == started.install_id
                && p.state == WireHarnessInstallState::Cancelled
            {
                return true;
            }
        }
        false
    });
    assert!(cancelled, "expected Cancelled HarnessInstallProgress event");

    let reap_deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let alive = Command::new("kill")
            .args(["-0", &child_pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !alive {
            break;
        }
        assert!(
            Instant::now() < reap_deadline,
            "descendant pid {child_pid} survived cancel"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
    engine.shutdown_blocking();
}
