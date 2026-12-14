mod common;

use std::{
    sync::{Arc, Mutex, atomic::Ordering},
    time::{Duration, Instant},
};

use base64::Engine;
use common::TestAuthority;
use sage_acp_protocol::contract::{ProjectGeneration, SageChatId};
use sage_terminal::{
    INPUT_BYTES, MAX_COLUMNS, MAX_PER_CHAT, MAX_ROWS, TerminalError, TerminalEventSink,
    TerminalHandle, TerminalOutputPushEvent, TerminalRevision, TerminalSessionPort,
};
use sage_test_support::temp_dir::TestTempDir;

#[derive(Default)]
struct RecordingSink(Mutex<Vec<u8>>);
impl RecordingSink {
    fn text(&self) -> String {
        String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
    }
}
impl TerminalEventSink for RecordingSink {
    fn emit_output(&self, event: TerminalOutputPushEvent) {
        if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(&event.bytes_base64) {
            self.0.lock().unwrap().extend_from_slice(&decoded);
        }
    }
}

async fn wait_for_text(sink: &RecordingSink, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !sink.text().contains(needle) {
        assert!(
            Instant::now() < deadline,
            "missing {needle:?} in {:?}",
            sink.text()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn pid_alive(pid: u32) -> bool {
    if cfg!(windows) {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).contains(&pid.to_string())
    } else {
        #[cfg(unix)]
        // SAFETY: `kill(pid, 0)` probes existence without delivering a signal.
        unsafe {
            libc::kill(pid as i32, 0) == 0
        }
        #[cfg(not(unix))]
        false
    }
}

#[tokio::test]
async fn real_pty_lifecycle_env_allowlist_and_descendant_containment() {
    let temp = TestTempDir::new("sage-terminal-lifecycle");
    let chat = SageChatId::new();
    let auth = TestAuthority::new(temp.path().to_path_buf(), chat.clone());
    let scope = auth.scope(Some(chat));
    let port = TerminalSessionPort::desktop();
    let sink = Arc::new(RecordingSink::default());

    let c = port
        .create(&auth, &scope, 80, 24, Some(Arc::clone(&sink) as _), None)
        .await
        .unwrap();
    assert!(!c.shell_path.is_empty() && port.active_session_count().unwrap() == 1);
    #[cfg(windows)]
    assert!(
        c.shell_path
            .to_ascii_lowercase()
            .ends_with("powershell.exe"),
        "Windows default shell must be PowerShell, got {}",
        c.shell_path
    );
    port.resize(&auth, &scope, c.handle, 100, 32).await.unwrap();

    assert!(
        std::env::var_os("CARGO_MANIFEST_DIR").is_some(),
        "cargo test must expose CARGO_MANIFEST_DIR in parent env so exclusion is non-trivial"
    );
    let env_file = temp.path().join("child.env");
    let env_cmd = if cfg!(windows) {
        "Get-ChildItem Env: | ForEach-Object { \"$($_.Name)=$($_.Value)\" } | Set-Content child.env; Write-Output \"ENV_$($env:NoDefaultCurrentDirectoryInExePath)_DONE\"\r\n"
    } else {
        "env > child.env && printf 'ENV_%s_DONE\\n' 1\n"
    };
    port.write_input(&auth, &scope, c.handle, env_cmd)
        .await
        .unwrap();
    wait_for_text(&sink, "ENV_1_DONE").await;
    let dumped = std::fs::read_to_string(&env_file).unwrap();
    let keys: Vec<String> = dumped
        .lines()
        .filter_map(|line| line.split_once('=').map(|(k, _)| k.to_ascii_uppercase()))
        .collect();
    let required = if cfg!(windows) {
        "NODEFAULTCURRENTDIRECTORYINEXEPATH"
    } else {
        "TERM"
    };
    assert!(keys.iter().any(|k| k == required));
    for forbidden in [
        "CARGO_MANIFEST_DIR",
        "CARGO_PKG_NAME",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
    ] {
        assert!(
            !keys.iter().any(|k| k == forbidden),
            "parent env var {forbidden} leaked into terminal child"
        );
    }
    let page = port
        .read_output(&auth, &scope, c.handle, 0, false)
        .await
        .unwrap();
    assert!(String::from_utf8_lossy(&page.bytes).contains("ENV_1_DONE"));

    let pid_file = temp.path().join("child.pid");
    let spawn_cmd = if cfg!(windows) {
        "Start-Process powershell -NoNewWindow -ArgumentList '-NoProfile','-Command','$PID | Set-Content child.pid; Start-Sleep 30'\r\n"
    } else {
        "sh -c 'trap \"\" HUP; sleep 60 & echo $! > child.pid'\n"
    };
    port.write_input(&auth, &scope, c.handle, spawn_cmd)
        .await
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(12);
    let pid: u32 = loop {
        if let Ok(raw) = std::fs::read_to_string(&pid_file)
            && let Ok(p) = raw.trim().parse::<u32>()
        {
            break p;
        }
        assert!(Instant::now() < deadline, "child.pid was not written");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    port.close(&auth, &scope, c.handle).await.unwrap();
    assert_eq!(port.active_session_count().unwrap(), 0);
    assert_eq!(
        port.read_output(&auth, &scope, c.handle, 0, false).await,
        Err(TerminalError::UnknownSession)
    );
    let kill_deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(pid) {
        assert!(
            Instant::now() < kill_deadline,
            "descendant pid {pid} survived close"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Clean exit path reports Ended on subsequent input, and shell override is honored.
    let c2 = port
        .create(&auth, &scope, 80, 24, None, Some("cmd"))
        .await
        .unwrap();
    #[cfg(windows)]
    assert!(
        c2.shell_path.to_ascii_lowercase().ends_with("cmd.exe"),
        "explicit cmd override must resolve to cmd.exe, got {}",
        c2.shell_path
    );
    port.write_input(
        &auth,
        &scope,
        c2.handle,
        if cfg!(windows) {
            "echo EXIT_%NoDefaultCurrentDirectoryInExePath%_MARKER & exit\r\n"
        } else {
            "printf 'EXIT_%s_MARKER\\n' 1 && exit\n"
        },
    )
    .await
    .unwrap();
    let end_deadline = Instant::now() + Duration::from_secs(10);
    let mut exit_cursor = 0u64;
    let mut drained = Vec::new();
    let mut saw_exited = false;
    while !saw_exited {
        assert!(
            Instant::now() < end_deadline,
            "shell output stream did not report exited"
        );
        let page = port
            .read_output(&auth, &scope, c2.handle, exit_cursor, true)
            .await
            .unwrap();
        exit_cursor = page.next_cursor;
        drained.extend_from_slice(&page.bytes);
        saw_exited = page.exited;
    }
    assert!(
        String::from_utf8_lossy(&drained).contains("EXIT_1_MARKER"),
        "final expanded output before exit was truncated: {:?}",
        String::from_utf8_lossy(&drained)
    );
    while port.write_input(&auth, &scope, c2.handle, "x").await != Err(TerminalError::Ended) {
        assert!(Instant::now() < end_deadline, "shell did not report Ended");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    port.close(&auth, &scope, c2.handle).await.unwrap();
}

#[tokio::test]
async fn bounds_isolation_reader_exclusivity_capacity_and_shutdown() {
    let temp = TestTempDir::new("sage-terminal-bounds");
    let chat = SageChatId::new();
    let auth = TestAuthority::new(temp.path().to_path_buf(), chat.clone());
    let (chat_scope, ws_scope) = (auth.scope(Some(chat.clone())), auth.scope(None));
    let port = TerminalSessionPort::desktop();

    for (cols, rows) in [(0, 24), (80, 0), (MAX_COLUMNS + 1, 24), (80, MAX_ROWS + 1)] {
        assert_eq!(
            port.create(&auth, &chat_scope, cols, rows, None, None)
                .await,
            Err(TerminalError::InvalidDimensions)
        );
    }
    assert_eq!(
        port.create(
            &auth,
            &auth.scope(Some(SageChatId::new())),
            80,
            24,
            None,
            None
        )
        .await,
        Err(TerminalError::InvalidScope)
    );

    let chat_t = port
        .create(&auth, &chat_scope, 80, 24, None, None)
        .await
        .unwrap();
    let ws_t = port
        .create(&auth, &ws_scope, 80, 24, None, None)
        .await
        .unwrap();
    assert_eq!(
        port.write_input(&auth, &chat_scope, chat_t.handle, "")
            .await,
        Err(TerminalError::InvalidInput)
    );
    assert_eq!(
        port.write_input(
            &auth,
            &chat_scope,
            chat_t.handle,
            &"a".repeat(INPUT_BYTES + 1)
        )
        .await,
        Err(TerminalError::InvalidInput)
    );
    let wrong_rev = TerminalHandle {
        revision: TerminalRevision::new(2),
        ..chat_t.handle
    };
    assert_eq!(
        port.resize(&auth, &chat_scope, wrong_rev, 80, 24).await,
        Err(TerminalError::InvalidScope)
    );
    assert_eq!(
        port.write_input(&auth, &chat_scope, ws_t.handle, "x").await,
        Err(TerminalError::InvalidScope)
    );

    let mut cursor = 0u64;
    loop {
        let p = port
            .read_output(&auth, &chat_scope, chat_t.handle, cursor, false)
            .await
            .unwrap();
        if p.next_cursor == cursor {
            break;
        }
        cursor = p.next_cursor;
    }
    let pending = port.read_output(&auth, &chat_scope, chat_t.handle, cursor, true);
    tokio::pin!(pending);
    tokio::select! {
        biased;
        res = &mut pending => { assert!(res.is_ok()); }
        _ = tokio::task::yield_now() => {
            assert_eq!(port.read_output(&auth, &chat_scope, chat_t.handle, cursor, false).await, Err(TerminalError::Busy));
        }
    }

    port.close_chat(&auth.project, &chat).unwrap();
    assert_eq!(port.active_session_count().unwrap(), 1);
    port.close(&auth, &ws_scope, ws_t.handle).await.unwrap();

    for _ in 0..MAX_PER_CHAT {
        port.create(&auth, &chat_scope, 80, 24, None, None)
            .await
            .unwrap();
    }
    assert_eq!(
        port.create(&auth, &chat_scope, 80, 24, None, None).await,
        Err(TerminalError::Capacity)
    );
    auth.generation.store(1, Ordering::SeqCst);
    assert_eq!(
        port.create(&auth, &chat_scope, 80, 24, None, None).await,
        Err(TerminalError::InvalidScope)
    );
    port.project_changed(&auth.project, ProjectGeneration::new(1).unwrap())
        .unwrap();
    assert_eq!(port.active_session_count().unwrap(), 0);
    port.create(&auth, &auth.scope(None), 80, 24, None, None)
        .await
        .unwrap();
    port.shutdown().unwrap();
    assert_eq!(port.active_session_count().unwrap(), 0);
}
