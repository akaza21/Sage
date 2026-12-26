use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use lsp_types::{Diagnostic, DiagnosticSeverity, Position, Range};
use sage_lsp::catalog::{archive_format_for_url, curated_release_asset_for};
use sage_lsp::download::parse_sha256_for_asset;
use sage_lsp::{
    ArchiveFormat, CancelHandle, DocumentChange, LspActivationMode, LspError, LspManager,
    LspManagerConfig, MAX_LIVE_LSP_SERVERS, ServerId, ServerOverride, canonical_uri_str_key,
    path_to_uri, uri_to_path,
};
use serde_json::Value;

fn report_line(line: &str) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn main() {
    if std::env::args().any(|arg| arg == "--fixture-lsp") {
        run_fixture_lsp_server();
        return;
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    rt.block_on(async {
        let mut passed = 0usize;
        contract_lifecycle_hover_definition_cancel_and_bounds().await;
        report_line("test contract_lifecycle_hover_definition_cancel_and_bounds ... ok");
        passed += 1;

        contract_lru_eviction_and_drop_reaps_children().await;
        report_line("test contract_lru_eviction_and_drop_reaps_children ... ok");
        passed += 1;

        contract_idle_ttl_and_editor_leave_shutdown().await;
        report_line("test contract_idle_ttl_and_editor_leave_shutdown ... ok");
        passed += 1;

        contract_windows_drive_uri_normalization().await;
        report_line("test contract_windows_drive_uri_normalization ... ok");
        passed += 1;

        contract_live_server_overrides_and_download_resolution().await;
        report_line("test contract_live_server_overrides_and_download_resolution ... ok");
        passed += 1;

        report_line(&format!(
            "\ntest result: ok. {passed} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
        ));
    });
}

async fn contract_lifecycle_hover_definition_cancel_and_bounds() {
    let dir = temp_dir("lifecycle");
    let exe = std::env::current_exe().expect("current_exe");
    let mut cfg = LspManagerConfig::default();
    cfg.overrides.insert(
        ServerId::RustAnalyzer,
        ServerOverride {
            program: exe,
            args: vec!["--fixture-lsp".into()],
            init_options: None,
        },
    );
    let mgr = LspManager::new(cfg);

    let file = dir.join("src").join("main.rs");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
    std::fs::write(&file, "fn main() {}\n").expect("write");

    assert!(matches!(
        LspManager::admit_document(&"a".repeat(2 * 1024 * 1024 + 1)),
        Err(LspError::FileTooLarge { .. })
    ));
    assert!(matches!(
        LspManager::admit_document(&"x".repeat(10_001)),
        Err(LspError::LineTooLong { .. })
    ));
    assert!(matches!(
        mgr.ensure_server(
            &dir,
            ServerId::RustAnalyzer,
            LspActivationMode::OnDemand,
            false
        )
        .await,
        Err(LspError::ActivationRequired { .. })
    ));

    // Refcounted open: opening twice sends only one didOpen.
    mgr.open_document(
        &dir,
        ServerId::RustAnalyzer,
        LspActivationMode::OnDemand,
        true,
        &file,
        "rust",
        "fn main() {}\n".to_owned(),
    )
    .await
    .expect("open 1");
    mgr.open_document(
        &dir,
        ServerId::RustAnalyzer,
        LspActivationMode::OnDemand,
        true,
        &file,
        "rust",
        "fn main() {}\n".to_owned(),
    )
    .await
    .expect("open 2");

    mgr.change_document(
        &dir,
        ServerId::RustAnalyzer,
        &file,
        DocumentChange {
            range: Some(Range::new(Position::new(0, 0), Position::new(0, 0))),
            text: "DIAG_TRIGGER ".to_owned(),
            full_text: None,
        },
    )
    .await
    .expect("didChange");

    let uri = path_to_uri(&file).expect("uri");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let diags = mgr.diagnostics().file_diagnostics(&dir, &uri);
        if !diags.is_empty() {
            assert_eq!(diags[0].diagnostic.message, "fixture-diag");
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for diagnostics"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let hover = mgr
        .hover(
            &dir,
            ServerId::RustAnalyzer,
            &file,
            Position::new(0, 2),
            None,
        )
        .await
        .expect("hover")
        .expect("hover some");
    let hover_json = serde_json::to_string(&hover).expect("serialize");
    assert!(hover_json.contains("fixture-hover"));

    let def = mgr
        .definition(
            &dir,
            ServerId::RustAnalyzer,
            &file,
            Position::new(0, 2),
            None,
        )
        .await
        .expect("definition")
        .expect("def some");
    assert!(
        serde_json::to_string(&def)
            .expect("json")
            .contains("main.rs")
    );

    // Slow hover at line 99 triggers $/cancelRequest when CancelHandle fires.
    let cancel = CancelHandle::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        c2.cancel();
    });
    let cancelled = mgr
        .hover(
            &dir,
            ServerId::RustAnalyzer,
            &file,
            Position::new(99, 0),
            Some(&cancel),
        )
        .await;
    assert!(matches!(cancelled, Err(LspError::Cancelled)));

    // Live RSS query returns a real OS value for running server.
    let info = mgr.live_servers().await;
    assert_eq!(info.len(), 1);
    let pid = info[0].pid.expect("pid");
    assert!(is_pid_alive(pid));
    assert!(
        mgr.server_rss_bytes(&dir, ServerId::RustAnalyzer)
            .await
            .is_some()
    );

    // First close keeps server doc open (ref_count 2 -> 1); second closes.
    mgr.close_document(&dir, ServerId::RustAnalyzer, &file)
        .await
        .expect("close 1");
    assert_eq!(mgr.live_servers().await[0].open_documents, 1);
    mgr.close_document(&dir, ServerId::RustAnalyzer, &file)
        .await
        .expect("close 2");
    assert_eq!(mgr.live_servers().await[0].open_documents, 0);

    mgr.shutdown_all().await;
    wait_pid_dead(pid);
    let _ = std::fs::remove_dir_all(&dir);
}

async fn contract_lru_eviction_and_drop_reaps_children() {
    let base = temp_dir("lru");
    let exe = std::env::current_exe().expect("current_exe");
    let mut cfg = LspManagerConfig::default();
    cfg.overrides.insert(
        ServerId::RustAnalyzer,
        ServerOverride {
            program: exe,
            args: vec!["--fixture-lsp".into()],
            init_options: None,
        },
    );
    let mgr = LspManager::new(cfg);

    let mut pids = Vec::new();
    for i in 0..=MAX_LIVE_LSP_SERVERS {
        let ws = base.join(format!("ws_{i}"));
        std::fs::create_dir_all(&ws).expect("mkdir");
        mgr.ensure_server(&ws, ServerId::RustAnalyzer, LspActivationMode::Auto, false)
            .await
            .expect("ensure");
        let servers = mgr.live_servers().await;
        for s in &servers {
            if s.key.workspace_root == ws
                && let Some(pid) = s.pid
            {
                pids.push(pid);
            }
        }
    }

    assert_eq!(mgr.live_server_count().await, MAX_LIVE_LSP_SERVERS);
    // LRU workspace (ws_0) was evicted when ws_3 started.
    wait_pid_dead(pids[0]);

    // Dropping the manager without calling shutdown_all must still reap remaining children.
    drop(mgr);
    for &pid in &pids[1..] {
        wait_pid_dead(pid);
    }
    let _ = std::fs::remove_dir_all(&base);
}

async fn contract_idle_ttl_and_editor_leave_shutdown() {
    let base = temp_dir("ttl");
    let exe = std::env::current_exe().expect("current_exe");
    let mut cfg = LspManagerConfig {
        editor_leave_sleep_ttl: Duration::from_millis(60),
        last_tab_idle_ttl: Duration::from_millis(60),
        ..Default::default()
    };
    cfg.overrides.insert(
        ServerId::RustAnalyzer,
        ServerOverride {
            program: exe,
            args: vec!["--fixture-lsp".into()],
            init_options: None,
        },
    );
    let mgr = LspManager::new(cfg);

    let ws1 = base.join("ws1");
    let f1 = ws1.join("a.rs");
    std::fs::create_dir_all(&ws1).expect("mkdir");
    std::fs::write(&f1, "fn a() {}\n").expect("write");

    mgr.open_document(
        &ws1,
        ServerId::RustAnalyzer,
        LspActivationMode::Auto,
        false,
        &f1,
        "rust",
        "fn a() {}\n".to_owned(),
    )
    .await
    .expect("open");
    let pid1 = mgr.live_servers().await[0].pid.expect("pid1");
    mgr.close_document(&ws1, ServerId::RustAnalyzer, &f1)
        .await
        .expect("close");
    tokio::time::sleep(Duration::from_millis(90)).await;
    assert_eq!(mgr.reap_idle_servers().await, 1);
    assert_eq!(mgr.live_server_count().await, 0);
    wait_pid_dead(pid1);

    // Leaving Editor mode shuts down even servers with open tabs after editor_leave_sleep_ttl.
    mgr.open_document(
        &ws1,
        ServerId::RustAnalyzer,
        LspActivationMode::Auto,
        false,
        &f1,
        "rust",
        "fn a() {}\n".to_owned(),
    )
    .await
    .expect("reopen");
    let pid2 = mgr.live_servers().await[0].pid.expect("pid2");
    mgr.set_editor_active(false).await;
    tokio::time::sleep(Duration::from_millis(90)).await;
    assert_eq!(mgr.reap_idle_servers().await, 1);
    wait_pid_dead(pid2);

    let _ = std::fs::remove_dir_all(&base);
}

async fn contract_windows_drive_uri_normalization() {
    let variants = [
        "file:///C:/repo/src/lib.rs",
        "file:///c:/repo/src/lib.rs",
        "file:///C%3A/repo/src/lib.rs",
        "file://localhost/C:/repo/src/lib.rs",
    ];
    let keys: HashSet<String> = variants
        .iter()
        .map(|raw| canonical_uri_str_key(raw))
        .collect();
    assert_eq!(
        keys.len(),
        1,
        "all Windows drive variants must share 1 key: {keys:?}"
    );
    assert!(keys.contains("file:///c:/repo/src/lib.rs"));

    #[cfg(windows)]
    {
        let plain = PathBuf::from(r"C:\repo\src\lib.rs");
        let verbatim = PathBuf::from(r"\\?\C:\repo\src\lib.rs");
        let u1 = path_to_uri(&plain).expect("plain uri");
        let u2 = path_to_uri(&verbatim).expect("verbatim uri");
        assert_eq!(u1.as_str(), "file:///c:/repo/src/lib.rs");
        assert_eq!(u1, u2);
        assert_eq!(uri_to_path(&u1).expect("roundtrip"), plain);

        // Diagnostics published with uppercase C: replace/update lowercase c: without duplicating.
        let store = sage_lsp::DiagnosticsStore::new();
        let upper_uri: lsp_types::Uri = "file:///C:/repo/src/lib.rs".parse().expect("uri");
        let lower_uri: lsp_types::Uri = "file:///c:/repo/src/lib.rs".parse().expect("uri");
        let diag = Diagnostic {
            range: Range::default(),
            severity: Some(DiagnosticSeverity::ERROR),
            message: "dup-check".to_owned(),
            ..Default::default()
        };
        store.replace_file_diagnostics(
            &plain,
            &upper_uri,
            sage_lsp::DiagnosticSource::Lsp(ServerId::RustAnalyzer),
            vec![diag],
        );
        assert_eq!(store.file_diagnostics(&plain, &lower_uri).len(), 1);
    }
    #[cfg(not(windows))]
    {
        let p = PathBuf::from("/tmp/sage_lsp_uri_test.rs");
        let u = path_to_uri(&p).expect("uri");
        assert_eq!(uri_to_path(&u).expect("roundtrip"), p);
    }
}

async fn contract_live_server_overrides_and_download_resolution() {
    let dir = temp_dir("live_overrides");
    let exe = std::env::current_exe().expect("current_exe");
    let mgr = LspManager::new(LspManagerConfig::default());

    // Disabling live blocks launch immediately without restarting LspManager.
    mgr.set_server_override(ServerId::RustAnalyzer, None, false);
    assert!(matches!(
        mgr.ensure_server(
            &dir,
            ServerId::RustAnalyzer,
            LspActivationMode::OnDemand,
            true
        )
        .await,
        Err(LspError::ServerDisabled { .. })
    ));

    // Setting an invalid custom path fails launch on next Start; valid custom path succeeds live.
    mgr.set_server_override(
        ServerId::RustAnalyzer,
        Some(ServerOverride {
            program: dir.join("missing-ra"),
            args: Vec::new(),
            init_options: None,
        }),
        true,
    );
    assert!(
        mgr.ensure_server(
            &dir,
            ServerId::RustAnalyzer,
            LspActivationMode::OnDemand,
            true
        )
        .await
        .is_err()
    );

    mgr.set_server_override(
        ServerId::RustAnalyzer,
        Some(ServerOverride {
            program: exe,
            args: vec!["--fixture-lsp".into()],
            init_options: None,
        }),
        true,
    );
    mgr.ensure_server(
        &dir,
        ServerId::RustAnalyzer,
        LspActivationMode::OnDemand,
        true,
    )
    .await
    .expect("live custom override starts immediately");
    assert_eq!(mgr.live_server_count().await, 1);
    mgr.stop_server(&dir, ServerId::RustAnalyzer)
        .await
        .expect("stop");

    // Re-disabling blocks restart; clearing removes both override and disabled flag.
    mgr.set_server_override(ServerId::RustAnalyzer, None, false);
    assert!(matches!(
        mgr.ensure_server(
            &dir,
            ServerId::RustAnalyzer,
            LspActivationMode::OnDemand,
            true
        )
        .await,
        Err(LspError::ServerDisabled { .. })
    ));
    mgr.clear_server_override(ServerId::RustAnalyzer);

    assert_eq!(
        archive_format_for_url(
            "https://github.com/astral-sh/ruff/releases/download/0.9.0/ruff-x86_64-pc-windows-msvc.zip?dl=1"
        ),
        ArchiveFormat::Zip
    );
    assert_eq!(
        archive_format_for_url(
            "https://github.com/astral-sh/ruff/releases/download/0.9.0/ruff.tar.gz"
        ),
        ArchiveFormat::TarGz
    );
    assert_eq!(
        archive_format_for_url(
            "https://github.com/rust-lang/rust-analyzer/releases/download/2025-01-01/ra.gz"
        ),
        ArchiveFormat::Gz
    );
    assert_eq!(
        archive_format_for_url(
            "https://github.com/biomejs/biome/releases/download/v1/biome-win32-x64.exe"
        ),
        ArchiveFormat::Raw
    );
    assert_eq!(
        curated_release_asset_for(ServerId::Ruff, "windows", "x86_64").map(|(_, a, f)| (a, f)),
        Some((
            "ruff-x86_64-pc-windows-msvc.zip".to_owned(),
            ArchiveFormat::Zip
        ))
    );
    let sha = "a".repeat(64);
    assert_eq!(
        parse_sha256_for_asset(
            &format!("{sha}  ruff-x86_64-pc-windows-msvc.zip"),
            "ruff-x86_64-pc-windows-msvc.zip"
        ),
        Some(sha.clone())
    );
    assert_eq!(
        parse_sha256_for_asset(
            &format!("<a href=\"ruff.zip\">ruff.zip</a><span>sha256:{sha}</span>"),
            "ruff.zip"
        ),
        Some(sha)
    );

    mgr.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&dir);
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "sage_lsp_test_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ));
    std::fs::create_dir_all(&dir).expect("mkdir");
    dir
}

fn is_pid_alive(pid: u32) -> bool {
    let target = sysinfo::Pid::from_u32(pid);
    let mut sys = sysinfo::System::new();
    sys.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::Some(&[target]),
        false,
        sysinfo::ProcessRefreshKind::nothing(),
    );
    sys.process(target).is_some()
}

fn wait_pid_dead(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while is_pid_alive(pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !is_pid_alive(pid),
        "child pid {pid} leaked after shutdown/drop"
    );
}

fn run_fixture_lsp_server() {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut reader = BufReader::new(stdin.lock());
    let mut writer = stdout.lock();
    let mut shutdown_seen = false;
    let mut cancelled_ids: HashSet<i64> = HashSet::new();

    while let Some(body) = read_sync_frame(&mut reader) {
        let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
            continue;
        };
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();

        match method {
            "initialize" => {
                let res = serde_json::json!({
                    "capabilities": {
                        "textDocumentSync": 2,
                        "hoverProvider": true,
                        "definitionProvider": true,
                        "completionProvider": {},
                        "codeActionProvider": true,
                        "documentSymbolProvider": true
                    }
                });
                write_sync_response(&mut writer, id, Some(res), None);
            }
            "$/cancelRequest" => {
                if let Some(cid) = msg.pointer("/params/id").and_then(Value::as_i64) {
                    cancelled_ids.insert(cid);
                }
            }
            "textDocument/didChange" => {
                let uri = msg
                    .pointer("/params/textDocument/uri")
                    .and_then(Value::as_str)
                    .unwrap_or("file:///unknown");
                let text = msg
                    .pointer("/params/contentChanges/0/text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if text.contains("DIAG_TRIGGER") {
                    let notif = serde_json::json!({
                        "jsonrpc": "2.0",
                        "method": "textDocument/publishDiagnostics",
                        "params": {
                            "uri": uri,
                            "diagnostics": [{
                                "range": {
                                    "start": { "line": 0, "character": 0 },
                                    "end": { "line": 0, "character": 5 }
                                },
                                "severity": 1,
                                "message": "fixture-diag"
                            }]
                        }
                    });
                    write_sync_frame(&mut writer, &serde_json::to_vec(&notif).expect("json"));
                }
            }
            "textDocument/hover" => {
                let line = msg
                    .pointer("/params/position/line")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                if line == 99 {
                    let req_id = id.as_ref().and_then(Value::as_i64).unwrap_or(-1);
                    let start = Instant::now();
                    while start.elapsed() < Duration::from_millis(250) {
                        std::thread::sleep(Duration::from_millis(10));
                        if cancelled_ids.contains(&req_id) {
                            break;
                        }
                    }
                    let err = serde_json::json!({ "code": -32800, "message": "Request cancelled" });
                    write_sync_response(&mut writer, id, None, Some(err));
                } else {
                    let res = serde_json::json!({
                        "contents": { "kind": "markdown", "value": "fixture-hover" }
                    });
                    write_sync_response(&mut writer, id, Some(res), None);
                }
            }
            "textDocument/definition" => {
                let uri = msg
                    .pointer("/params/textDocument/uri")
                    .cloned()
                    .unwrap_or(Value::String("file:///unknown".to_owned()));
                let res = serde_json::json!([{
                    "targetUri": uri,
                    "targetRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 4 } },
                    "targetSelectionRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 4 } }
                }]);
                write_sync_response(&mut writer, id, Some(res), None);
            }
            "shutdown" => {
                shutdown_seen = true;
                write_sync_response(&mut writer, id, Some(Value::Null), None);
            }
            "exit" => {
                std::process::exit(if shutdown_seen { 0 } else { 1 });
            }
            _ if id.is_some() => {
                write_sync_response(&mut writer, id, Some(Value::Null), None);
            }
            _ => {}
        }
    }
}

fn read_sync_frame(reader: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut content_len = None;
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).ok()?;
        if n == 0 {
            return None;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            content_len = v.trim().parse::<usize>().ok();
        }
    }
    let len = content_len?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn write_sync_response(
    writer: &mut impl Write,
    id: Option<Value>,
    result: Option<Value>,
    error: Option<Value>,
) {
    let payload = if let Some(err) = error {
        serde_json::json!({ "jsonrpc": "2.0", "id": id, "error": err })
    } else {
        serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result.unwrap_or(Value::Null) })
    };
    write_sync_frame(writer, &serde_json::to_vec(&payload).expect("json"));
}

fn write_sync_frame(writer: &mut impl Write, body: &[u8]) {
    let _ = write!(writer, "Content-Length: {}\r\n\r\n", body.len());
    let _ = writer.write_all(body);
    let _ = writer.flush();
}
