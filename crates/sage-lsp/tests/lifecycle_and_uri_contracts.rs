use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lsp_types::{Diagnostic, DiagnosticSeverity, Position, Range};
use sage_lsp::catalog::{archive_format_for_url, curated_release_asset_for};
use sage_lsp::download::parse_sha256_for_asset;
use sage_lsp::transport::{MAX_FRAME_BYTES, read_lsp_frame, write_lsp_frame};
use sage_lsp::{
    ArchiveFormat, CancelHandle, DocumentChange, LspActivationMode, LspError, LspEvent, LspManager,
    LspManagerConfig, MAX_LIVE_LSP_SERVERS, ServerId, ServerOverride, canonical_uri_str_key,
    path_to_uri, uri_to_path,
};
use serde_json::{Value, json};

fn report_line(line: &str) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn fixture_override() -> ServerOverride {
    ServerOverride {
        program: std::env::current_exe().expect("current_exe"),
        args: vec!["--fixture-lsp".into()],
        init_options: None,
    }
}

fn fixture_mgr(ttl_ms: Option<u64>) -> LspManager {
    let mut cfg = LspManagerConfig::default();
    if let Some(ms) = ttl_ms {
        let d = Duration::from_millis(ms);
        (cfg.editor_leave_sleep_ttl, cfg.last_tab_idle_ttl) = (d, d);
    }
    cfg.overrides
        .insert(ServerId::RustAnalyzer, fixture_override());
    LspManager::new(cfg)
}

async fn open_rust(mgr: &LspManager, ws: &Path, file: &Path, mode: LspActivationMode, user: bool) {
    mgr.open_document(
        ws,
        ServerId::RustAnalyzer,
        mode,
        user,
        file,
        "rust",
        "fn main() {}\n".to_owned(),
    )
    .await
    .expect("open_document");
}

async fn trigger_diag_and_wait(mgr: &LspManager, ws: &Path, file: &Path) -> lsp_types::Uri {
    let ch = DocumentChange {
        range: Some(Range::new(Position::new(0, 0), Position::new(0, 0))),
        text: "DIAG_TRIGGER ".to_owned(),
        full_text: None,
    };
    mgr.change_document(ws, ServerId::RustAnalyzer, file, ch)
        .await
        .expect("didChange");
    let uri = path_to_uri(file).expect("uri");
    let deadline = Instant::now() + Duration::from_secs(5);
    while mgr.diagnostics().file_diagnostics(ws, &uri).is_empty() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for diagnostics"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    uri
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
        macro_rules! run_case {
            ($($f:ident),+ $(,)?) => {
                let mut passed = 0usize;
                $(
                    $f().await;
                    report_line(concat!("test ", stringify!($f), " ... ok"));
                    passed += 1;
                )+
                report_line(&format!(
                    "\ntest result: ok. {passed} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
                ));
            };
        }
        run_case!(
            contract_lifecycle_hover_definition_cancel_and_bounds,
            contract_lru_eviction_and_drop_reaps_children,
            contract_idle_ttl_and_editor_leave_shutdown,
            contract_windows_drive_uri_normalization,
            contract_live_server_overrides_and_download_resolution,
            contract_crash_mid_request_clears_diags_and_allows_restart,
            contract_transport_frame_caps_and_uri_security,
        );
    });
}

async fn contract_lifecycle_hover_definition_cancel_and_bounds() {
    let dir = temp_dir("lifecycle");
    let mgr = fixture_mgr(None);
    let file = dir.join("src").join("main.rs");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "fn main() {}\n").unwrap();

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

    open_rust(&mgr, &dir, &file, LspActivationMode::OnDemand, true).await;
    open_rust(&mgr, &dir, &file, LspActivationMode::OnDemand, true).await;
    let uri = trigger_diag_and_wait(&mgr, &dir, &file).await;
    assert_eq!(
        mgr.diagnostics().file_diagnostics(&dir, &uri)[0]
            .diagnostic
            .message,
        "fixture-diag"
    );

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
    assert!(
        serde_json::to_string(&hover)
            .unwrap()
            .contains("fixture-hover")
    );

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
    assert!(serde_json::to_string(&def).unwrap().contains("main.rs"));

    let cancel = CancelHandle::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(40)).await;
        c2.cancel();
    });
    assert!(matches!(
        mgr.hover(
            &dir,
            ServerId::RustAnalyzer,
            &file,
            Position::new(99, 0),
            Some(&cancel)
        )
        .await,
        Err(LspError::Cancelled)
    ));

    let info = mgr.live_servers().await;
    let pid = info[0].pid.expect("pid");
    assert!(is_pid_alive(pid));
    assert!(
        mgr.server_rss_bytes(&dir, ServerId::RustAnalyzer)
            .await
            .is_some()
    );

    mgr.close_document(&dir, ServerId::RustAnalyzer, &file)
        .await
        .unwrap();
    assert_eq!(mgr.live_servers().await[0].open_documents, 1);
    mgr.close_document(&dir, ServerId::RustAnalyzer, &file)
        .await
        .unwrap();
    assert_eq!(mgr.live_servers().await[0].open_documents, 0);

    mgr.stop_server(&dir, ServerId::RustAnalyzer).await.unwrap();
    assert!(mgr.diagnostics().file_diagnostics(&dir, &uri).is_empty());
    wait_pid_dead(pid);
    let _ = std::fs::remove_dir_all(&dir);
}

async fn contract_lru_eviction_and_drop_reaps_children() {
    let base = temp_dir("lru");
    let mgr = fixture_mgr(None);
    let mut pids = Vec::new();
    for i in 0..=MAX_LIVE_LSP_SERVERS {
        let ws = base.join(format!("ws_{i}"));
        std::fs::create_dir_all(&ws).unwrap();
        mgr.ensure_server(&ws, ServerId::RustAnalyzer, LspActivationMode::Auto, false)
            .await
            .unwrap();
        if let Some(pid) = mgr
            .live_servers()
            .await
            .into_iter()
            .find(|s| s.key.workspace_root == ws)
            .and_then(|s| s.pid)
        {
            pids.push(pid);
        }
    }
    assert_eq!(mgr.live_server_count().await, MAX_LIVE_LSP_SERVERS);
    wait_pid_dead(pids[0]);
    drop(mgr);
    for &pid in &pids[1..] {
        wait_pid_dead(pid);
    }
    let _ = std::fs::remove_dir_all(&base);
}

async fn contract_idle_ttl_and_editor_leave_shutdown() {
    let base = temp_dir("ttl");
    let mgr = fixture_mgr(Some(60));
    let ws1 = base.join("ws1");
    let f1 = ws1.join("a.rs");
    std::fs::create_dir_all(&ws1).unwrap();
    std::fs::write(&f1, "fn a() {}\n").unwrap();

    open_rust(&mgr, &ws1, &f1, LspActivationMode::Auto, false).await;
    let pid1 = mgr.live_servers().await[0].pid.expect("pid1");
    mgr.close_document(&ws1, ServerId::RustAnalyzer, &f1)
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(90)).await;
    assert_eq!(mgr.reap_idle_servers().await, 1);
    assert_eq!(mgr.live_server_count().await, 0);
    wait_pid_dead(pid1);

    open_rust(&mgr, &ws1, &f1, LspActivationMode::Auto, false).await;
    let pid2 = mgr.live_servers().await[0].pid.expect("pid2");
    mgr.set_editor_active(false).await;
    tokio::time::sleep(Duration::from_millis(90)).await;
    assert_eq!(mgr.reap_idle_servers().await, 1);
    wait_pid_dead(pid2);
    let _ = std::fs::remove_dir_all(&base);
}

async fn contract_windows_drive_uri_normalization() {
    let keys: HashSet<String> = [
        "file:///C:/repo/src/lib.rs",
        "file:///c:/repo/src/lib.rs",
        "file:///C%3A/repo/src/lib.rs",
        "file://localhost/C:/repo/src/lib.rs",
    ]
    .iter()
    .map(|raw| canonical_uri_str_key(raw))
    .collect();
    assert_eq!(keys.len(), 1, "expected 1 key: {keys:?}");
    assert!(keys.contains("file:///c:/repo/src/lib.rs"));

    #[cfg(windows)]
    {
        let plain = PathBuf::from(r"C:\repo\src\lib.rs");
        let u1 = path_to_uri(&plain).unwrap();
        let u2 = path_to_uri(&PathBuf::from(r"\\?\C:\repo\src\lib.rs")).unwrap();
        assert_eq!(u1.as_str(), "file:///c:/repo/src/lib.rs");
        assert_eq!(u1, u2);
        assert_eq!(uri_to_path(&u1).unwrap(), plain);

        let store = sage_lsp::DiagnosticsStore::new();
        let diag = Diagnostic {
            range: Range::default(),
            severity: Some(DiagnosticSeverity::ERROR),
            message: "dup-check".into(),
            ..Default::default()
        };
        store.replace_file_diagnostics(
            &plain,
            &"file:///C:/repo/src/lib.rs".parse().unwrap(),
            sage_lsp::DiagnosticSource::Lsp(ServerId::RustAnalyzer),
            vec![diag],
        );
        assert_eq!(
            store
                .file_diagnostics(&plain, &"file:///c:/repo/src/lib.rs".parse().unwrap())
                .len(),
            1
        );
    }
    #[cfg(not(windows))]
    {
        let p = PathBuf::from("/tmp/sage_lsp_uri_test.rs");
        assert_eq!(uri_to_path(&path_to_uri(&p).unwrap()).unwrap(), p);
    }
}

async fn contract_live_server_overrides_and_download_resolution() {
    let dir = temp_dir("live_overrides");
    let mgr = LspManager::new(LspManagerConfig::default());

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

    mgr.set_server_override(ServerId::RustAnalyzer, Some(fixture_override()), true);
    mgr.ensure_server(
        &dir,
        ServerId::RustAnalyzer,
        LspActivationMode::OnDemand,
        true,
    )
    .await
    .unwrap();
    assert_eq!(mgr.live_server_count().await, 1);
    mgr.stop_server(&dir, ServerId::RustAnalyzer).await.unwrap();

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

    mgr.set_server_override(ServerId::RustAnalyzer, Some(fixture_override()), true);
    mgr.ensure_server(
        &dir,
        ServerId::RustAnalyzer,
        LspActivationMode::OnDemand,
        true,
    )
    .await
    .unwrap();
    let wf = mgr
        .hover(
            &dir,
            ServerId::RustAnalyzer,
            &dir.join("lib.rs"),
            Position::new(77, 0),
            None,
        )
        .await
        .unwrap()
        .unwrap();
    assert!(
        serde_json::to_string(&wf)
            .unwrap()
            .contains("workspace-folders:1")
    );

    for (url, fmt) in [
        (
            "https://github.com/astral-sh/ruff/releases/download/0.9.0/ruff-x86_64-pc-windows-msvc.zip?dl=1",
            ArchiveFormat::Zip,
        ),
        (
            "https://github.com/astral-sh/ruff/releases/download/0.9.0/ruff.tar.gz",
            ArchiveFormat::TarGz,
        ),
        (
            "https://github.com/rust-lang/rust-analyzer/releases/download/2025-01-01/ra.gz",
            ArchiveFormat::Gz,
        ),
        (
            "https://github.com/biomejs/biome/releases/download/v1/biome-win32-x64.exe",
            ArchiveFormat::Raw,
        ),
    ] {
        assert_eq!(archive_format_for_url(url), fmt);
    }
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

async fn contract_crash_mid_request_clears_diags_and_allows_restart() {
    let dir = temp_dir("crash");
    let mgr = fixture_mgr(None);
    let mut rx = mgr.subscribe();
    let file = dir.join("src").join("crash.rs");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "fn main() {}\n").unwrap();

    open_rust(&mgr, &dir, &file, LspActivationMode::OnDemand, true).await;
    let uri = trigger_diag_and_wait(&mgr, &dir, &file).await;

    let res = mgr
        .hover(
            &dir,
            ServerId::RustAnalyzer,
            &file,
            Position::new(98, 0),
            None,
        )
        .await;
    assert!(matches!(res, Err(LspError::TransportClosed)), "got {res:?}");

    let deadline = Instant::now() + Duration::from_secs(5);
    let (mut saw_err, mut saw_stop) = (false, false);
    loop {
        while let Ok(ev) = rx.try_recv() {
            match ev {
                LspEvent::ServerError { .. } => saw_err = true,
                LspEvent::ServerStopped { .. } => saw_stop = true,
                _ => {}
            }
        }
        if mgr.live_servers().await.is_empty()
            && mgr.diagnostics().file_diagnostics(&dir, &uri).is_empty()
            && saw_err
            && saw_stop
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for crash cleanup"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    open_rust(&mgr, &dir, &file, LspActivationMode::OnDemand, true).await;
    assert_eq!(mgr.live_servers().await.len(), 1);
    mgr.shutdown_all().await;
    let _ = std::fs::remove_dir_all(&dir);
}

async fn contract_transport_frame_caps_and_uri_security() {
    let mut sink = Vec::new();
    let oversized = vec![b'a'; MAX_FRAME_BYTES + 1];
    assert!(matches!(
        write_lsp_frame(&mut sink, &oversized).await,
        Err(LspError::FrameTooLarge { .. })
    ));

    let bad_len = format!("Content-Length: {}\r\n\r\n", MAX_FRAME_BYTES + 1);
    assert!(matches!(
        read_lsp_frame(&mut tokio::io::BufReader::new(bad_len.as_bytes())).await,
        Err(LspError::FrameTooLarge { .. })
    ));

    let bad_hdr = format!("X-Pad: {}\r\n\r\n", "a".repeat(9000));
    assert!(matches!(
        read_lsp_frame(&mut tokio::io::BufReader::new(bad_hdr.as_bytes())).await,
        Err(LspError::MalformedHeader(_))
    ));

    for unsafe_uri in [
        "file://evil-host/share/x.ts",
        "file://192.168.1.5/share/x.ts",
        "file:////server/share/x.ts",
        "file:///%5C%5Cserver%5Cshare%5Cx.ts",
    ] {
        assert!(
            uri_to_path(&unsafe_uri.parse().unwrap()).is_err(),
            "{unsafe_uri}"
        );
    }
    assert_eq!(
        canonical_uri_str_key("file:///C:/repo/packages/%40org/a%2Bb%281%29%21%2C.ts"),
        "file:///c:/repo/packages/@org/a+b(1)!,.ts"
    );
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
    let (stdin, stdout) = (std::io::stdin(), std::io::stdout());
    let (mut reader, mut writer) = (BufReader::new(stdin.lock()), stdout.lock());
    let (mut shutdown_seen, mut cancelled_ids) = (false, HashSet::new());

    while let Some(body) = read_sync_frame(&mut reader) {
        let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
            continue;
        };
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        let id = msg.get("id").cloned();
        match method {
            "initialize" => write_sync_reply(
                &mut writer,
                id,
                Some(json!({
                    "capabilities": {
                        "textDocumentSync": 2, "hoverProvider": true, "definitionProvider": true,
                        "completionProvider": {}, "codeActionProvider": true, "documentSymbolProvider": true
                    }
                })),
                None,
            ),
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
                    write_sync_frame(&mut writer, &serde_json::to_vec(&json!({
                        "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
                        "params": { "uri": uri, "diagnostics": [{
                            "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 5 } },
                            "severity": 1, "message": "fixture-diag"
                        }]}
                    })).unwrap());
                }
            }
            "textDocument/hover" => match msg
                .pointer("/params/position/line")
                .and_then(Value::as_u64)
                .unwrap_or(0)
            {
                99 => {
                    let req_id = id.as_ref().and_then(Value::as_i64).unwrap_or(-1);
                    let start = Instant::now();
                    while start.elapsed() < Duration::from_millis(250)
                        && !cancelled_ids.contains(&req_id)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    write_sync_reply(
                        &mut writer,
                        id,
                        None,
                        Some(json!({ "code": -32800, "message": "Request cancelled" })),
                    );
                }
                98 => std::process::exit(1),
                77 => {
                    write_sync_frame(&mut writer, &serde_json::to_vec(&json!({
                        "jsonrpc": "2.0", "id": 9001, "method": "workspace/workspaceFolders", "params": Value::Null
                    })).unwrap());
                    let reply: Value =
                        serde_json::from_slice(&read_sync_frame(&mut reader).unwrap()).unwrap();
                    let count = reply
                        .get("result")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    write_sync_reply(
                        &mut writer,
                        id,
                        Some(
                            json!({ "contents": { "kind": "markdown", "value": format!("workspace-folders:{count}") } }),
                        ),
                        None,
                    );
                }
                _ => write_sync_reply(
                    &mut writer,
                    id,
                    Some(json!({ "contents": { "kind": "markdown", "value": "fixture-hover" } })),
                    None,
                ),
            },
            "textDocument/definition" => {
                let uri = msg
                    .pointer("/params/textDocument/uri")
                    .cloned()
                    .unwrap_or(Value::String("file:///unknown".into()));
                write_sync_reply(
                    &mut writer,
                    id,
                    Some(json!([{
                        "targetUri": uri,
                        "targetRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 4 } },
                        "targetSelectionRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 4 } }
                    }])),
                    None,
                );
            }
            "shutdown" => {
                shutdown_seen = true;
                write_sync_reply(&mut writer, id, Some(Value::Null), None);
            }
            "exit" => std::process::exit(if shutdown_seen { 0 } else { 1 }),
            _ if id.is_some() => write_sync_reply(&mut writer, id, Some(Value::Null), None),
            _ => {}
        }
    }
}

fn read_sync_frame(reader: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let t = line.trim_end_matches(['\r', '\n']);
        if t.is_empty() {
            break;
        }
        if let Some((k, v)) = t.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse().ok();
        }
    }
    let mut buf = vec![0u8; len?];
    reader.read_exact(&mut buf).ok()?;
    Some(buf)
}

fn write_sync_reply(
    writer: &mut impl Write,
    id: Option<Value>,
    result: Option<Value>,
    error: Option<Value>,
) {
    let p = match error {
        Some(err) => json!({ "jsonrpc": "2.0", "id": id, "error": err }),
        None => json!({ "jsonrpc": "2.0", "id": id, "result": result.unwrap_or(Value::Null) }),
    };
    write_sync_frame(writer, &serde_json::to_vec(&p).unwrap());
}

fn write_sync_frame(writer: &mut impl Write, body: &[u8]) {
    let _ = write!(writer, "Content-Length: {}\r\n\r\n", body.len());
    let _ = writer.write_all(body);
    let _ = writer.flush();
}
