use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use lsp_types::{Diagnostic, DiagnosticSeverity, Position, Range};
use sage_gpui::editor::symbols::{MAX_SYMBOL_INPUT_BYTES, document_symbols};
use sage_gpui::runtime::{
    BackendRuntime, MAX_PROBLEMS_ROWS, ProblemScopeFilter, ProblemSeverityFilter,
    filter_diagnostics, resolve_problem_resource,
};
use sage_lsp::{
    DiagnosticSource, DiagnosticsStore, LspActivationMode, LspError, LspManager, LspManagerConfig,
    ServerId, ServerOverride, canonical_uri_key, path_to_uri,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::SettingsStore;
use serde_json::Value;

fn main() {
    if std::env::args().any(|arg| arg == "--fixture-lsp") {
        run_fixture_lsp_server();
        return;
    }

    contract_settings_modes_and_overrides();
    contract_problems_filtering_cap_and_jump_resolution();
    contract_tree_sitter_symbols_and_size_cap();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio");
    rt.block_on(contract_on_demand_default_and_lifecycle());
}

fn contract_settings_modes_and_overrides() {
    let dir = TestTempDir::new("sage-lsp-settings");
    let store = SettingsStore::open(&dir.join("settings.db")).expect("open settings");
    assert_eq!(store.lsp_activation_mode(None), "onDemand");

    for (mode, expected) in [("off", "off"), ("lintOnly", "lintOnly"), ("auto", "auto")] {
        let mut map = BTreeMap::new();
        map.insert("editor.lsp.mode".into(), Value::String(mode.into()));
        store.set_editor_settings(&map).expect("set user");
        assert_eq!(store.lsp_activation_mode(None), expected);
    }
    store
        .set_project_editor_setting(
            "proj-1",
            "editor.lsp.mode",
            Some(&Value::String("lintOnly".into())),
        )
        .expect("proj");
    assert_eq!(store.lsp_activation_mode(Some("proj-1")), "lintOnly");

    store
        .set_lsp_server_override("rust-analyzer", Some("/custom/ra"), false)
        .expect("set override");
    let saved = store.lsp_server_overrides().expect("read overrides");
    assert_eq!(
        saved.get("rust-analyzer"),
        Some(&(Some("/custom/ra".into()), false))
    );
    store
        .clear_lsp_server_override("rust-analyzer")
        .expect("clear override");
    assert!(store.lsp_server_overrides().expect("read").is_empty());

    let runtime = BackendRuntime::open_in(dir.join("rt")).expect("open runtime");
    assert_eq!(
        runtime.lsp().mode_for_project(None),
        LspActivationMode::OnDemand
    );
    runtime.lsp().shutdown_all_blocking();
}

fn contract_problems_filtering_cap_and_jump_resolution() {
    let dir = TestTempDir::new("sage-lsp-problems");
    let ws = dir.join("workspace");
    let (file_a, file_b) = (ws.join("src").join("a.rs"), ws.join("src").join("b.rs"));
    std::fs::create_dir_all(file_a.parent().unwrap()).unwrap();
    std::fs::write(&file_a, "fn a() {}\n").unwrap();
    std::fs::write(&file_b, "fn b() {}\n").unwrap();

    let store = DiagnosticsStore::new();
    let (uri_a, uri_b) = (path_to_uri(&file_a).unwrap(), path_to_uri(&file_b).unwrap());
    let mk_diag = |line, sev, msg: &str| Diagnostic {
        range: Range::new(Position::new(line, 0), Position::new(line, 1)),
        severity: Some(sev),
        message: msg.into(),
        ..Default::default()
    };
    let many: Vec<_> = (0..550)
        .map(|i| mk_diag(i, DiagnosticSeverity::ERROR, &format!("err {i}")))
        .collect();
    store.replace_file_diagnostics(
        &ws,
        &uri_a,
        DiagnosticSource::Lsp(ServerId::RustAnalyzer),
        many,
    );
    store.replace_file_diagnostics(
        &ws,
        &uri_b,
        DiagnosticSource::Lsp(ServerId::RustAnalyzer),
        vec![mk_diag(0, DiagnosticSeverity::WARNING, "warn b")],
    );

    let all = store.workspace_diagnostics(&ws);
    assert_eq!(
        filter_diagnostics(
            all.clone(),
            ProblemSeverityFilter::All,
            ProblemScopeFilter::Workspace,
            None
        )
        .len(),
        MAX_PROBLEMS_ROWS
    );
    assert_eq!(
        filter_diagnostics(
            all.clone(),
            ProblemSeverityFilter::Warnings,
            ProblemScopeFilter::Workspace,
            None
        )
        .len(),
        1
    );
    assert_eq!(
        filter_diagnostics(
            all,
            ProblemSeverityFilter::Warnings,
            ProblemScopeFilter::CurrentFile,
            Some(&canonical_uri_key(&uri_b))
        )
        .len(),
        1
    );

    let res = resolve_problem_resource(&[("root-1".into(), ws.clone())], &uri_a).expect("resolved");
    assert_eq!(
        (res.root_id.as_str(), res.relative_path.as_str()),
        ("root-1", "src/a.rs")
    );
}

fn contract_tree_sitter_symbols_and_size_cap() {
    let rs = r#"
// fn commented_out() {}
const S: &str = "struct InString {}";
pub struct Widget { id: u32 }
impl Widget {
    pub fn render(&self) {}
}
"#;
    let rs_syms = document_symbols(rs, "src/widget.rs");
    let names: Vec<_> = rs_syms.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"Widget") && names.contains(&"render"));
    assert!(!names.contains(&"commented_out") && !names.contains(&"InString"));
    let render_sym = rs_syms.iter().find(|s| s.name == "render").unwrap();
    assert!(
        render_sym.depth >= 1,
        "expected nested impl method depth, got {rs_syms:?}"
    );

    let ts = "export interface User { id: string }\nexport function greet(u: User) {}\n";
    let ts_syms = document_symbols(ts, "src/user.ts");
    assert!(
        ts_syms
            .iter()
            .any(|s| s.name == "User" && s.kind == "interface")
    );
    assert!(
        ts_syms
            .iter()
            .any(|s| s.name == "greet" && s.kind == "function")
    );

    let py = "class Greeter:\n    def hello(self):\n        pass\n";
    let py_syms = document_symbols(py, "app.py");
    assert!(
        py_syms
            .iter()
            .any(|s| s.name == "Greeter" && s.kind == "class")
    );
    assert!(py_syms.iter().any(|s| s.name == "hello" && s.depth >= 1));

    let go = "type Config struct{}\nfunc Run() {}\n";
    let go_syms = document_symbols(go, "main.go");
    assert!(go_syms.iter().any(|s| s.name == "Config"));
    assert!(
        go_syms
            .iter()
            .any(|s| s.name == "Run" && s.kind == "function")
    );

    let huge = "fn f() {}\n".repeat((MAX_SYMBOL_INPUT_BYTES / 10) + 50);
    assert!(huge.len() > MAX_SYMBOL_INPUT_BYTES);
    assert!(document_symbols(&huge, "huge.rs").is_empty());
}

async fn contract_on_demand_default_and_lifecycle() {
    let dir = TestTempDir::new("sage-lsp-lifecycle");
    let exe = std::env::current_exe().expect("current_exe");
    let mut cfg = LspManagerConfig {
        last_tab_idle_ttl: Duration::from_secs(60),
        editor_leave_sleep_ttl: Duration::from_millis(80),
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

    for (mode, user_initiated) in [
        (LspActivationMode::OnDemand, false),
        (LspActivationMode::Off, true),
        (LspActivationMode::LintOnly, true),
    ] {
        let res = mgr
            .ensure_server(dir.path(), ServerId::RustAnalyzer, mode, user_initiated)
            .await;
        assert!(
            matches!(
                res,
                Err(LspError::ActivationRequired { .. } | LspError::ServerDisabled { .. })
            ),
            "expected blocked for {mode:?}, got {res:?}"
        );
        assert!(mgr.live_servers().await.is_empty());
    }

    mgr.set_editor_active(true).await;
    mgr.ensure_server(
        dir.path(),
        ServerId::RustAnalyzer,
        LspActivationMode::OnDemand,
        true,
    )
    .await
    .expect("explicit onDemand start");
    assert_eq!(mgr.live_servers().await.len(), 1);

    mgr.set_editor_active(false).await;
    tokio::time::sleep(Duration::from_millis(120)).await;
    let reaped = mgr.reap_idle_servers().await;
    assert_eq!(reaped, 1);
    assert!(mgr.live_servers().await.is_empty());

    mgr.set_editor_active(true).await;
    mgr.ensure_server(
        dir.path(),
        ServerId::RustAnalyzer,
        LspActivationMode::OnDemand,
        true,
    )
    .await
    .expect("restart");
    mgr.shutdown_all().await;
    let deadline = Instant::now() + Duration::from_secs(2);
    while !mgr.live_servers().await.is_empty() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(mgr.live_servers().await.is_empty());
}

fn run_fixture_lsp_server() {
    let mut reader = BufReader::new(std::io::stdin().lock());
    let mut writer = std::io::stdout().lock();
    while let Some(msg) = read_lsp_frame(&mut reader) {
        let method = msg.get("method").and_then(Value::as_str);
        if let Some(id) = msg.get("id").cloned() {
            let result = match method {
                Some("initialize") => {
                    serde_json::json!({ "capabilities": { "textDocumentSync": 2 } })
                }
                _ => Value::Null,
            };
            let reply = serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result });
            let body = serde_json::to_vec(&reply).unwrap();
            let _ = write!(writer, "Content-Length: {}\r\n\r\n", body.len());
            let _ = writer.write_all(&body);
            let _ = writer.flush();
        } else if method == Some("exit") {
            break;
        }
    }
}

fn read_lsp_frame<R: BufRead>(reader: &mut R) -> Option<Value> {
    let (mut len, mut line) = (0usize, String::new());
    loop {
        line.clear();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some(v) = trimmed.strip_prefix("Content-Length:") {
            len = v.trim().parse().ok()?;
        }
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}
