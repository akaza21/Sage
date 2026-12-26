use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size};
use gpui_base::input::GoToDefinition;
use lsp_types::{Diagnostic, DiagnosticSeverity, Position, Range};
use sage_domain::chat::WorkbenchWindowMode;
use sage_domain::resource::ResourceRef;
use sage_gpui::editor::symbols::{MAX_SYMBOL_INPUT_BYTES, document_symbols};
use sage_gpui::runtime::{
    BackendRuntime, MAX_PROBLEMS_ROWS, ProblemScopeFilter, ProblemSeverityFilter,
    filter_diagnostics, resolve_problem_resource,
};
use sage_gpui::shell::WorkbenchView;
use sage_gpui::state::WorkbenchState;
use sage_lsp::{
    DiagnosticSource, DiagnosticsStore, LspActivationMode, LspError, LspManager, LspManagerConfig,
    ServerId, ServerOverride, canonical_uri_key, path_to_uri,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::SettingsStore;
use serde_json::Value;

fn report_line(line: &str) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn main() {
    if std::env::args().any(|arg| arg == "--fixture-lsp" || arg == "--stdio") {
        run_fixture_lsp_server();
        return;
    }

    let mut passed = 0usize;
    contract_settings_modes_and_overrides();
    report_line("test contract_settings_modes_and_overrides ... ok");
    passed += 1;

    contract_problems_filtering_cap_and_jump_resolution();
    report_line("test contract_problems_filtering_cap_and_jump_resolution ... ok");
    passed += 1;

    contract_tree_sitter_symbols_and_size_cap();
    report_line("test contract_tree_sitter_symbols_and_size_cap ... ok");
    passed += 1;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio");
    rt.block_on(contract_on_demand_default_and_lifecycle());
    report_line("test contract_on_demand_default_and_lifecycle ... ok");
    passed += 1;

    contract_gpui_server_stopped_auto_mode_and_external_definitions();
    report_line("test contract_gpui_server_stopped_auto_mode_and_external_definitions ... ok");
    passed += 1;

    report_line(&format!(
        "\ntest result: ok. {passed} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
    ));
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

    // Live LspRuntime override sync: applies immediately without restarting BackendRuntime.
    let exe = std::env::current_exe().expect("current_exe");
    let exe_str = exe.to_string_lossy().into_owned();
    let ws = dir.join("ws_live");
    std::fs::create_dir_all(&ws).unwrap();
    runtime
        .lsp()
        .set_server_override(ServerId::Vtsls, Some(&exe_str), true)
        .expect("live set override");
    let entry = runtime.lsp().server_status_for(Some(&ws), ServerId::Vtsls);
    assert_eq!(entry.installed_path.as_deref(), Some(exe.as_path()));
    assert!(entry.enabled);
    runtime.lsp().start_server_async(
        ws.clone(),
        ServerId::Vtsls,
        LspActivationMode::OnDemand,
        true,
        false,
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while !runtime
        .lsp()
        .server_status_for(Some(&ws), ServerId::Vtsls)
        .running
    {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for live override start"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    runtime
        .lsp()
        .set_server_override(ServerId::Vtsls, Some(&exe_str), false)
        .expect("live disable");
    while !runtime.lsp().live_servers_sync().is_empty() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for disable stop"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(matches!(
        runtime
            .tokio_handle()
            .block_on(runtime.lsp().manager().ensure_server(
                &ws,
                ServerId::Vtsls,
                LspActivationMode::OnDemand,
                true,
            )),
        Err(LspError::ServerDisabled { .. })
    ));
    runtime
        .lsp()
        .clear_server_override(ServerId::Vtsls)
        .expect("clear override");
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

fn settle_ui(vcx: &mut VisualTestContext) {
    vcx.executor().run_until_parked();
    let _ = vcx.refresh();
    vcx.executor().run_until_parked();
    std::thread::sleep(Duration::from_millis(20));
    let _ = vcx.refresh();
}

fn wait_ui(
    vcx: &mut VisualTestContext,
    label: &str,
    mut cond: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        settle_ui(vcx);
        if cond(vcx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for: {label}");
}

fn focus_body_and_copy(vcx: &mut VisualTestContext) -> String {
    let body = vcx.debug_bounds("code-tab-editor-body").expect("body");
    vcx.simulate_mouse_down(body.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(body.center(), MouseButton::Left, Modifiers::default());
    settle_ui(vcx);
    vcx.simulate_keystrokes("secondary-a");
    settle_ui(vcx);
    vcx.simulate_keystrokes("secondary-c");
    settle_ui(vcx);
    vcx.read_from_clipboard()
        .and_then(|i| i.text())
        .unwrap_or_default()
}

fn contract_gpui_server_stopped_auto_mode_and_external_definitions() {
    let dir = TestTempDir::new("sage-gpui-lsp-e2e");
    let ws = dir.join("repo");
    let ext_dir = dir.join("external_stdlib");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::create_dir_all(ws.join("node_modules/pkg")).unwrap();
    std::fs::create_dir_all(&ext_dir).unwrap();

    let ext_file = ext_dir.join("lib.ts");
    let ext_huge = ext_dir.join("huge.d.ts");
    let nm_file = ws.join("node_modules/pkg/index.d.ts");
    std::fs::write(&ext_file, "export const stdlibVal = 42;\n").unwrap();
    std::fs::write(&ext_huge, "x".repeat(2 * 1024 * 1024 + 64)).unwrap();
    std::fs::write(&nm_file, "export type Pkg = string;\n").unwrap();

    let ext_uri = path_to_uri(&ext_file).unwrap();
    let huge_uri = path_to_uri(&ext_huge).unwrap();
    let nm_uri = path_to_uri(&nm_file).unwrap();

    let app_ts = ws.join("src/app.ts");
    let nm_ts = ws.join("src/nm.ts");
    let huge_ts = ws.join("src/huge.ts");
    std::fs::write(
        &app_ts,
        format!("// DEF_TARGET:{}\nconst a = 1;\n", ext_uri.as_str()),
    )
    .unwrap();
    std::fs::write(
        &nm_ts,
        format!("// DEF_TARGET:{}\nconst b = 2;\n", nm_uri.as_str()),
    )
    .unwrap();
    std::fs::write(
        &huge_ts,
        format!("// DEF_TARGET:{}\nconst c = 3;\n", huge_uri.as_str()),
    )
    .unwrap();

    let rt = BackendRuntime::open_in(dir.join("profile")).unwrap();
    let exe = std::env::current_exe().unwrap();
    rt.lsp()
        .set_server_override(ServerId::Vtsls, Some(&exe.to_string_lossy()), true)
        .unwrap();
    rt.settings()
        .set_editor_settings(&BTreeMap::from([(
            "workbench.startupEditor".into(),
            "none".into(),
        )]))
        .unwrap();
    let proj = rt.create_project(&ws).unwrap().project.unwrap();
    let root_id = proj.roots[0].id.clone();

    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt.clone());
        s.window_mode = WorkbenchWindowMode::Editor;
        s.overlay = None;
        s.show_startup_editor();
        s
    });
    let shown = state.clone();
    let window = cx.add_window(move |w, cx| WorkbenchView::new(shown, w, cx));
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle_ui(&mut vcx);

    let open_rel = |rel: &str, vcx: &mut VisualTestContext| {
        let res = ResourceRef {
            root_id: root_id.clone(),
            relative_path: rel.into(),
        };
        state.update(vcx, |s, cx| {
            s.create_chat_in_project(&proj.id, cx);
            s.window_mode = WorkbenchWindowMode::Editor;
            s.open_file_tab(res, cx);
        });
        wait_ui(vcx, "editor body", |v| {
            v.debug_bounds("code-tab-editor-body").is_some()
        });
    };
    open_rel("src/app.ts", &mut vcx);
    assert!(
        rt.lsp().live_servers_sync().is_empty(),
        "onDemand stays 0 B idle"
    );

    // Switching editor.lsp.mode -> "auto" opens already-open tab immediately.
    state.update(&mut vcx, |s, cx| {
        s.save_editor_setting("editor.lsp.mode", "auto".into(), cx);
    });
    wait_ui(&mut vcx, "auto mode starts server and opens doc", |_| {
        rt.lsp()
            .live_servers_sync()
            .iter()
            .any(|s| s.key.server_id == ServerId::Vtsls && s.open_documents == 1)
    });

    // Stopping server resets LspDocStream.opened; restarting re-sends didOpen so edits trigger diagnostics.
    rt.lsp().stop_server_async(ws.clone(), ServerId::Vtsls);
    wait_ui(&mut vcx, "server stopped", |_| {
        rt.lsp().live_servers_sync().is_empty()
    });

    rt.lsp().start_server_async(
        ws.clone(),
        ServerId::Vtsls,
        LspActivationMode::Auto,
        true,
        false,
    );
    wait_ui(&mut vcx, "restarted server re-opened document", |_| {
        rt.lsp()
            .live_servers_sync()
            .iter()
            .any(|s| s.key.server_id == ServerId::Vtsls && s.open_documents == 1)
    });

    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_mouse_down(body.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(body.center(), MouseButton::Left, Modifiers::default());
    settle_ui(&mut vcx);
    vcx.simulate_input("DIAG_TRIGGER ");
    wait_ui(
        &mut vcx,
        "didChange after restart produces diagnostic",
        |_| {
            rt.lsp()
                .cached_workspace_counts(std::slice::from_ref(&ws))
                .errors
                == 1
        },
    );

    // External Go-to-Definition opens outside-workspace target in read-only tab.
    vcx.dispatch_action(GoToDefinition);
    wait_ui(&mut vcx, "external definition tab", |v| {
        state.read_with(v, |s, _| s.editor_tabs.iter().any(|t| t.title == "lib.ts"))
    });
    let ext_before = focus_body_and_copy(&mut vcx);
    assert!(ext_before.contains("stdlibVal"), "got: {ext_before}");
    vcx.simulate_input("MUTATION");
    settle_ui(&mut vcx);
    assert_eq!(
        focus_body_and_copy(&mut vcx),
        ext_before,
        "external definition must be read-only"
    );

    // In-workspace node_modules definition opens read-only.
    open_rel("src/nm.ts", &mut vcx);
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_mouse_down(body.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(body.center(), MouseButton::Left, Modifiers::default());
    settle_ui(&mut vcx);
    vcx.dispatch_action(GoToDefinition);
    wait_ui(&mut vcx, "node_modules definition tab", |v| {
        state.read_with(v, |s, _| {
            s.editor_tabs.iter().any(|t| t.title == "index.d.ts")
        })
    });
    let nm_before = focus_body_and_copy(&mut vcx);
    assert!(nm_before.contains("export type Pkg"), "got: {nm_before}");
    vcx.simulate_input("MUTATION");
    settle_ui(&mut vcx);
    assert_eq!(
        focus_body_and_copy(&mut vcx),
        nm_before,
        "node_modules definition must be read-only"
    );

    // External definition > 2 MiB is blocked with a toast without opening a tab.
    open_rel("src/huge.ts", &mut vcx);
    let body = vcx.debug_bounds("code-tab-editor-body").unwrap();
    vcx.simulate_mouse_down(body.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(body.center(), MouseButton::Left, Modifiers::default());
    settle_ui(&mut vcx);
    vcx.dispatch_action(GoToDefinition);
    wait_ui(&mut vcx, "2 MiB toast", |v| {
        state.read_with(v, |s, _| {
            s.toasts.iter().any(|t| t.message.contains("2 MiB limit"))
                && !s.editor_tabs.iter().any(|t| t.title == "huge.d.ts")
        })
    });

    // Clicking status bar LSP pill -> "Language Settings…" opens Surface Settings -> Editor -> Languages.
    let pill = vcx
        .debug_bounds("editor-status-lsp")
        .expect("editor-status-lsp pill");
    vcx.simulate_mouse_down(pill.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(pill.center(), MouseButton::Left, Modifiers::default());
    wait_ui(&mut vcx, "lsp-settings menu item", |v| {
        v.debug_bounds("lsp-settings").is_some()
    });
    let item = vcx.debug_bounds("lsp-settings").expect("lsp-settings item");
    vcx.simulate_mouse_down(item.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(item.center(), MouseButton::Left, Modifiers::default());
    wait_ui(&mut vcx, "Surface Settings -> Editor -> Languages", |v| {
        state.read_with(v, |s, _| {
            s.window_mode == WorkbenchWindowMode::Surface && s.settings_page_open()
        }) && v.debug_bounds("settings-editor-languages-page").is_some()
    });

    rt.lsp().shutdown_all_blocking();
}

fn run_fixture_lsp_server() {
    let mut reader = BufReader::new(std::io::stdin().lock());
    let mut writer = std::io::stdout().lock();
    let mut docs: HashMap<String, String> = HashMap::new();
    while let Some(msg) = read_lsp_frame(&mut reader) {
        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id").cloned();
        match method {
            Some("initialize") => {
                let res = serde_json::json!({
                    "capabilities": {
                        "textDocumentSync": 1,
                        "definitionProvider": true,
                        "hoverProvider": true
                    }
                });
                write_lsp_reply(&mut writer, id, res);
            }
            Some("textDocument/didOpen") => {
                if let (Some(uri), Some(text)) = (
                    msg.pointer("/params/textDocument/uri")
                        .and_then(Value::as_str),
                    msg.pointer("/params/textDocument/text")
                        .and_then(Value::as_str),
                ) {
                    docs.insert(canonical_uri_key(&uri.parse().unwrap()), text.to_owned());
                }
            }
            Some("textDocument/didChange") => {
                if let (Some(uri), Some(text)) = (
                    msg.pointer("/params/textDocument/uri")
                        .and_then(Value::as_str),
                    msg.pointer("/params/contentChanges/0/text")
                        .and_then(Value::as_str),
                ) {
                    docs.insert(canonical_uri_key(&uri.parse().unwrap()), text.to_owned());
                    if text.contains("DIAG_TRIGGER") {
                        let notif = serde_json::json!({
                            "jsonrpc": "2.0",
                            "method": "textDocument/publishDiagnostics",
                            "params": {
                                "uri": uri,
                                "diagnostics": [{
                                    "range": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 5 } },
                                    "severity": 1,
                                    "message": "fixture-diag"
                                }]
                            }
                        });
                        write_lsp_msg(&mut writer, &notif);
                    }
                }
            }
            Some("textDocument/definition") => {
                let uri = msg
                    .pointer("/params/textDocument/uri")
                    .and_then(Value::as_str)
                    .unwrap_or("file:///unknown");
                let disk_text = uri
                    .parse::<lsp_types::Uri>()
                    .ok()
                    .and_then(|u| sage_lsp::uri_to_path(&u).ok())
                    .and_then(|p| std::fs::read_to_string(p).ok());
                let target_uri = docs
                    .get(&canonical_uri_key(&uri.parse().unwrap()))
                    .map(String::as_str)
                    .or(disk_text.as_deref())
                    .and_then(|t| t.lines().find_map(|l| l.strip_prefix("// DEF_TARGET:")))
                    .unwrap_or(uri)
                    .trim();
                let res = serde_json::json!([{
                    "targetUri": target_uri,
                    "targetRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
                    "targetSelectionRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } }
                }]);
                write_lsp_reply(&mut writer, id, res);
            }
            Some("shutdown") => write_lsp_reply(&mut writer, id, Value::Null),
            Some("exit") => break,
            _ if id.is_some() => write_lsp_reply(&mut writer, id, Value::Null),
            _ => {}
        }
    }
}

fn write_lsp_reply(writer: &mut impl Write, id: Option<Value>, result: Value) {
    let reply = serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result });
    write_lsp_msg(writer, &reply);
}

fn write_lsp_msg(writer: &mut impl Write, payload: &Value) {
    let body = serde_json::to_vec(payload).unwrap();
    let _ = write!(writer, "Content-Length: {}\r\n\r\n", body.len());
    let _ = writer.write_all(&body);
    let _ = writer.flush();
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
