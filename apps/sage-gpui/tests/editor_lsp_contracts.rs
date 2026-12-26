use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, px, size,
};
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
use serde_json::{Value, json};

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
    if std::env::args().any(|arg| arg == "--message-format=json") {
        let _ = std::fs::write(".clippy_ran", "1");
        return;
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio");
    let mut passed = 0usize;
    macro_rules! run_sync {
        ($($f:ident),+ $(,)?) => {
            $(
                $f();
                report_line(concat!("test ", stringify!($f), " ... ok"));
                passed += 1;
            )+
        };
    }
    run_sync!(
        contract_settings_modes_and_overrides,
        contract_problems_filtering_cap_and_jump_resolution,
        contract_tree_sitter_symbols_and_size_cap,
    );
    rt.block_on(contract_on_demand_default_and_lifecycle());
    report_line("test contract_on_demand_default_and_lifecycle ... ok");
    passed += 1;
    run_sync!(
        contract_gpui_server_stopped_auto_mode_and_external_definitions,
        contract_linter_mode_opt_in_and_stale_open_doc_ttl,
        contract_utf16_astral_positions_and_squiggles,
    );
    report_line(&format!(
        "\ntest result: ok. {passed} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"
    ));
}

fn wait_until(label: &str, mut cond: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for {label}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn contract_settings_modes_and_overrides() {
    let dir = TestTempDir::new("sage-lsp-settings");
    let store = SettingsStore::open(&dir.join("settings.db")).expect("open settings");
    assert_eq!(store.lsp_activation_mode(None), "onDemand");

    for mode in ["off", "lintOnly", "auto"] {
        store
            .set_editor_settings(&BTreeMap::from([(
                "editor.lsp.mode".into(),
                Value::String(mode.into()),
            )]))
            .unwrap();
        assert_eq!(store.lsp_activation_mode(None), mode);
    }
    store
        .set_project_editor_setting(
            "proj-1",
            "editor.lsp.mode",
            Some(&Value::String("lintOnly".into())),
        )
        .unwrap();
    assert_eq!(store.lsp_activation_mode(Some("proj-1")), "lintOnly");

    store
        .set_lsp_server_override("rust-analyzer", Some("/custom/ra"), false)
        .unwrap();
    assert_eq!(
        store.lsp_server_overrides().unwrap().get("rust-analyzer"),
        Some(&(Some("/custom/ra".into()), false))
    );
    store.clear_lsp_server_override("rust-analyzer").unwrap();
    assert!(store.lsp_server_overrides().unwrap().is_empty());

    let runtime = BackendRuntime::open_in(dir.join("rt")).unwrap();
    assert_eq!(
        runtime.lsp().mode_for_project(None),
        LspActivationMode::OnDemand
    );

    let exe = std::env::current_exe().unwrap();
    let exe_str = exe.to_string_lossy().into_owned();
    let ws = dir.join("ws_live");
    std::fs::create_dir_all(&ws).unwrap();
    runtime
        .lsp()
        .set_server_override(ServerId::Vtsls, Some(&exe_str), true)
        .unwrap();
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
    wait_until("live override start", || {
        runtime
            .lsp()
            .server_status_for(Some(&ws), ServerId::Vtsls)
            .running
    });
    runtime
        .lsp()
        .set_server_override(ServerId::Vtsls, Some(&exe_str), false)
        .unwrap();
    wait_until("disable stop", || {
        runtime.lsp().live_servers_sync().is_empty()
    });
    assert!(matches!(
        runtime
            .tokio_handle()
            .block_on(runtime.lsp().manager().ensure_server(
                &ws,
                ServerId::Vtsls,
                LspActivationMode::OnDemand,
                true
            )),
        Err(LspError::ServerDisabled { .. })
    ));
    runtime
        .lsp()
        .clear_server_override(ServerId::Vtsls)
        .unwrap();
    runtime.lsp().shutdown_all_blocking();
}

fn contract_problems_filtering_cap_and_jump_resolution() {
    let dir = TestTempDir::new("sage-lsp-problems");
    let ws = dir.join("workspace");
    let (file_a, file_b) = (ws.join("src/a.rs"), ws.join("src/b.rs"));
    std::fs::create_dir_all(file_a.parent().unwrap()).unwrap();
    std::fs::write(&file_a, "fn a() {}\n").unwrap();
    std::fs::write(&file_b, "fn b() {}\n").unwrap();

    let store = DiagnosticsStore::new();
    let (uri_a, uri_b) = (path_to_uri(&file_a).unwrap(), path_to_uri(&file_b).unwrap());
    let mk = |line, sev, msg: &str| Diagnostic {
        range: Range::new(Position::new(line, 0), Position::new(line, 1)),
        severity: Some(sev),
        message: msg.into(),
        ..Default::default()
    };
    let many: Vec<_> = (0..550)
        .map(|i| mk(i, DiagnosticSeverity::ERROR, &format!("err {i}")))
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
        vec![mk(0, DiagnosticSeverity::WARNING, "warn b")],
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

    let res = resolve_problem_resource(&[("root-1".into(), ws.clone())], &uri_a).unwrap();
    assert_eq!(
        (res.root_id.as_str(), res.relative_path.as_str()),
        ("root-1", "src/a.rs")
    );
}

fn contract_tree_sitter_symbols_and_size_cap() {
    type SymExpect<'a> = (&'a str, Option<&'a str>, usize);
    let cases: &[(&str, &str, &[SymExpect<'_>])] = &[
        (
            "src/widget.rs",
            "// fn commented_out() {}\nconst S: &str = \"struct InString {}\";\npub struct Widget { id: u32 }\nimpl Widget {\n    pub fn render(&self) {}\n}\n",
            &[("Widget", None, 0), ("render", None, 1)],
        ),
        (
            "src/user.ts",
            "export interface User { id: string }\nexport function greet(u: User) {}\n",
            &[
                ("User", Some("interface"), 0),
                ("greet", Some("function"), 0),
            ],
        ),
        (
            "app.py",
            "class Greeter:\n    def hello(self):\n        pass\n",
            &[("Greeter", Some("class"), 0), ("hello", None, 1)],
        ),
        (
            "main.go",
            "type Config struct{}\nfunc Run() {}\n",
            &[("Config", None, 0), ("Run", Some("function"), 0)],
        ),
    ];
    for &(path, src, expected) in cases {
        let syms = document_symbols(src, path);
        assert!(
            !syms
                .iter()
                .any(|s| matches!(s.name.as_str(), "commented_out" | "InString"))
        );
        for &(name, kind, min_depth) in expected {
            assert!(
                syms.iter().any(|s| s.name == name
                    && kind.is_none_or(|k| s.kind == k)
                    && s.depth >= min_depth),
                "missing {name} in {path}: {syms:?}"
            );
        }
    }
    let huge = "fn f() {}\n".repeat((MAX_SYMBOL_INPUT_BYTES / 10) + 50);
    assert!(huge.len() > MAX_SYMBOL_INPUT_BYTES && document_symbols(&huge, "huge.rs").is_empty());
}

async fn contract_on_demand_default_and_lifecycle() {
    let dir = TestTempDir::new("sage-lsp-lifecycle");
    let mut cfg = LspManagerConfig {
        last_tab_idle_ttl: Duration::from_secs(60),
        editor_leave_sleep_ttl: Duration::from_millis(80),
        ..Default::default()
    };
    cfg.overrides.insert(
        ServerId::RustAnalyzer,
        ServerOverride {
            program: std::env::current_exe().unwrap(),
            args: vec!["--fixture-lsp".into()],
            init_options: None,
        },
    );
    let mgr = LspManager::new(cfg);

    for (mode, user) in [
        (LspActivationMode::OnDemand, false),
        (LspActivationMode::Off, true),
        (LspActivationMode::LintOnly, true),
    ] {
        let res = mgr
            .ensure_server(dir.path(), ServerId::RustAnalyzer, mode, user)
            .await;
        assert!(matches!(
            res,
            Err(LspError::ActivationRequired { .. } | LspError::ServerDisabled { .. })
        ));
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
    .unwrap();
    assert_eq!(mgr.live_servers().await.len(), 1);

    mgr.set_editor_active(false).await;
    tokio::time::sleep(Duration::from_millis(120)).await;
    assert_eq!(mgr.reap_idle_servers().await, 1);
    assert!(mgr.live_servers().await.is_empty());

    mgr.set_editor_active(true).await;
    mgr.ensure_server(
        dir.path(),
        ServerId::RustAnalyzer,
        LspActivationMode::OnDemand,
        true,
    )
    .await
    .unwrap();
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

fn setup_editor_window(
    rt: &BackendRuntime,
    startup_welcome: bool,
) -> (TestAppContext, Entity<WorkbenchState>, VisualTestContext) {
    let mut cx = TestAppContext::single();
    cx.executor().allow_parking();
    cx.update(|cx| {
        gpui_component::init(cx);
        sage_gpui::shell::register_keybindings(cx);
    });
    let rt_c = rt.clone();
    let state = cx.new(|_| {
        let mut s = WorkbenchState::new(rt_c);
        s.window_mode = WorkbenchWindowMode::Editor;
        s.overlay = None;
        if startup_welcome {
            s.show_startup_editor();
        }
        s
    });
    let shown = state.clone();
    let window = cx.add_window(move |w, cx| WorkbenchView::new(shown, w, cx));
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);
    vcx.simulate_resize(size(px(1280.0), px(800.0)));
    settle_ui(&mut vcx);
    (cx, state, vcx)
}

fn open_rel_tab(
    state: &Entity<WorkbenchState>,
    vcx: &mut VisualTestContext,
    pid: &str,
    root_id: &str,
    rel: &str,
) {
    let res = ResourceRef {
        root_id: root_id.into(),
        relative_path: rel.into(),
    };
    state.update(vcx, |s, cx| {
        s.create_chat_in_project(pid, cx);
        s.window_mode = WorkbenchWindowMode::Editor;
        s.open_file_tab(res, cx);
    });
    wait_ui(vcx, "editor body", |v| {
        v.debug_bounds("code-tab-editor-body").is_some()
    });
}

fn click_body(vcx: &mut VisualTestContext) {
    let body = vcx.debug_bounds("code-tab-editor-body").expect("body");
    vcx.simulate_mouse_down(body.center(), MouseButton::Left, Modifiers::default());
    vcx.simulate_mouse_up(body.center(), MouseButton::Left, Modifiers::default());
    settle_ui(vcx);
}

fn focus_body_and_copy(vcx: &mut VisualTestContext) -> String {
    click_body(vcx);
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
    let (ws, ext_dir) = (dir.join("repo"), dir.join("external_stdlib"));
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::create_dir_all(ws.join("node_modules/pkg")).unwrap();
    std::fs::create_dir_all(&ext_dir).unwrap();

    let (ext_file, ext_huge, nm_file) = (
        ext_dir.join("lib.ts"),
        ext_dir.join("huge.d.ts"),
        ws.join("node_modules/pkg/index.d.ts"),
    );
    std::fs::write(&ext_file, "export const stdlibVal = 42;\n").unwrap();
    std::fs::write(&ext_huge, "x".repeat(2 * 1024 * 1024 + 64)).unwrap();
    std::fs::write(&nm_file, "export type Pkg = string;\n").unwrap();
    for (rel, target, var) in [
        ("src/app.ts", &ext_file, "a = 1"),
        ("src/nm.ts", &nm_file, "b = 2"),
        ("src/huge.ts", &ext_huge, "c = 3"),
    ] {
        std::fs::write(
            ws.join(rel),
            format!(
                "// DEF_TARGET:{}\nconst {var};\n",
                path_to_uri(target).unwrap().as_str()
            ),
        )
        .unwrap();
    }

    let rt = BackendRuntime::open_in(dir.join("profile")).unwrap();
    rt.lsp()
        .set_server_override(
            ServerId::Vtsls,
            Some(&std::env::current_exe().unwrap().to_string_lossy()),
            true,
        )
        .unwrap();
    rt.settings()
        .set_editor_settings(&BTreeMap::from([(
            "workbench.startupEditor".into(),
            "none".into(),
        )]))
        .unwrap();
    let proj = rt.create_project(&ws).unwrap().project.unwrap();
    let root_id = proj.roots[0].id.clone();

    let (_cx, state, mut vcx) = setup_editor_window(&rt, true);
    open_rel_tab(&state, &mut vcx, &proj.id, &root_id, "src/app.ts");
    assert!(
        rt.lsp().live_servers_sync().is_empty(),
        "onDemand stays 0 B idle"
    );

    state.update(&mut vcx, |s, cx| {
        s.save_editor_setting("editor.lsp.mode", "auto".into(), cx)
    });
    wait_ui(&mut vcx, "auto mode starts server and opens doc", |_| {
        rt.lsp()
            .live_servers_sync()
            .iter()
            .any(|s| s.key.server_id == ServerId::Vtsls && s.open_documents == 1)
    });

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

    click_body(&mut vcx);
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

    for (rel, tab_title, snippet) in [
        ("src/app.ts", "lib.ts", "stdlibVal"),
        ("src/nm.ts", "index.d.ts", "export type Pkg"),
    ] {
        if rel != "src/app.ts" {
            open_rel_tab(&state, &mut vcx, &proj.id, &root_id, rel);
            click_body(&mut vcx);
        }
        vcx.dispatch_action(GoToDefinition);
        wait_ui(&mut vcx, tab_title, |v| {
            state.read_with(v, |s, _| s.editor_tabs.iter().any(|t| t.title == tab_title))
        });
        let before = focus_body_and_copy(&mut vcx);
        assert!(before.contains(snippet), "got: {before}");
        vcx.simulate_input("MUTATION");
        settle_ui(&mut vcx);
        assert_eq!(
            focus_body_and_copy(&mut vcx),
            before,
            "{tab_title} must be read-only"
        );
    }

    open_rel_tab(&state, &mut vcx, &proj.id, &root_id, "src/huge.ts");
    click_body(&mut vcx);
    vcx.dispatch_action(GoToDefinition);
    wait_ui(&mut vcx, "2 MiB toast", |v| {
        state.read_with(v, |s, _| {
            s.toasts.iter().any(|t| t.message.contains("2 MiB limit"))
                && !s.editor_tabs.iter().any(|t| t.title == "huge.d.ts")
        })
    });

    for sel in ["editor-status-lsp", "lsp-settings"] {
        wait_ui(&mut vcx, sel, |v| v.debug_bounds(sel).is_some());
        let b = vcx.debug_bounds(sel).unwrap();
        vcx.simulate_mouse_down(b.center(), MouseButton::Left, Modifiers::default());
        vcx.simulate_mouse_up(b.center(), MouseButton::Left, Modifiers::default());
    }
    wait_ui(&mut vcx, "Surface Settings -> Editor -> Languages", |v| {
        state.read_with(v, |s, _| {
            s.window_mode == WorkbenchWindowMode::Surface && s.settings_page_open()
        }) && v.debug_bounds("settings-editor-languages-page").is_some()
    });
    rt.lsp().shutdown_all_blocking();
}

fn contract_linter_mode_opt_in_and_stale_open_doc_ttl() {
    let dir = TestTempDir::new("sage-gpui-lsp-gate-and-ttl");
    let ws = dir.join("repo");
    std::fs::create_dir_all(ws.join("src")).unwrap();
    let (rs_file, ts_file) = (ws.join("src/lib.rs"), ws.join("src/a.ts"));
    std::fs::write(&rs_file, "pub fn x() {}\n").unwrap();
    std::fs::write(&ts_file, "export const a = 1;\n").unwrap();
    std::fs::write(ws.join(".slow_init"), "1").unwrap();

    let rt = BackendRuntime::open_in(dir.join("profile")).unwrap();
    let exe_str = std::env::current_exe()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    rt.lsp()
        .set_server_override(ServerId::CargoClippy, Some(&exe_str), true)
        .unwrap();
    rt.lsp()
        .set_server_override(ServerId::Vtsls, Some(&exe_str), true)
        .unwrap();
    let proj = rt.create_project(&ws).unwrap().project.unwrap();
    let marker = ws.join(".clippy_ran");

    let run_clippy = || {
        rt.tokio_handle()
            .block_on(rt.lsp().run_linters_on_save(Some(&proj.id), &ws, &rs_file))
    };
    let set_mode = |m: &str| {
        rt.settings()
            .set_project_editor_setting(&proj.id, "editor.lsp.mode", Some(&Value::String(m.into())))
            .unwrap()
    };

    run_clippy();
    assert!(!marker.exists(), "OnDemand must not auto-run cargo clippy");
    set_mode("auto");
    run_clippy();
    assert!(
        !marker.exists(),
        "Auto must block clippy without project opt-in"
    );
    rt.lsp()
        .set_project_tool_enabled(ws.clone(), ServerId::CargoClippy, true);
    run_clippy();
    assert!(marker.exists(), "Opted-in clippy should run in Auto mode");
    let _ = std::fs::remove_file(&marker);
    set_mode("off");
    run_clippy();
    assert!(
        !marker.exists(),
        "Off mode must block even opted-in linters"
    );

    set_mode("auto");
    let (_cx, state, mut vcx) = setup_editor_window(&rt, false);
    open_rel_tab(&state, &mut vcx, &proj.id, &proj.roots[0].id, "src/a.ts");
    state.update(&mut vcx, |s, cx| {
        if let Some(tab_id) = s.editor_tabs.first().map(|t| t.id.clone()) {
            s.close_editor_tab(&tab_id, cx);
        }
    });
    wait_ui(&mut vcx, "slow-init finished with 0 open docs", |_| {
        rt.lsp()
            .live_servers_sync()
            .iter()
            .any(|s| s.key.server_id == ServerId::Vtsls && s.open_documents == 0)
    });
    rt.lsp().shutdown_all_blocking();
}

fn contract_utf16_astral_positions_and_squiggles() {
    let dir = TestTempDir::new("sage-gpui-lsp-utf16");
    let (ws, ext) = (dir.join("repo"), dir.join("ext"));
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::create_dir_all(&ext).unwrap();
    std::fs::write(ws.join(".incremental"), "1").unwrap();

    let target_file = ext.join("utf16_def.ts");
    std::fs::write(&target_file, "export const ok = 1;\n").unwrap();
    std::fs::write(
        ws.join("src/astral.ts"),
        format!(
            "// \"🦀\" DIAG_HERE\n// DEF_TARGET:{}\n",
            path_to_uri(&target_file).unwrap().as_str()
        ),
    )
    .unwrap();

    let rt = BackendRuntime::open_in(dir.join("profile")).unwrap();
    rt.lsp()
        .set_server_override(
            ServerId::Vtsls,
            Some(&std::env::current_exe().unwrap().to_string_lossy()),
            true,
        )
        .unwrap();
    rt.settings()
        .set_editor_settings(&BTreeMap::from([
            ("workbench.startupEditor".into(), "none".into()),
            ("editor.lsp.mode".into(), "auto".into()),
        ]))
        .unwrap();
    let proj = rt.create_project(&ws).unwrap().project.unwrap();

    let (_cx, state, mut vcx) = setup_editor_window(&rt, false);
    open_rel_tab(
        &state,
        &mut vcx,
        &proj.id,
        &proj.roots[0].id,
        "src/astral.ts",
    );
    wait_ui(&mut vcx, "astral file opened in LSP", |_| {
        rt.lsp()
            .live_servers_sync()
            .iter()
            .any(|s| s.key.server_id == ServerId::Vtsls && s.open_documents == 1)
    });

    click_body(&mut vcx);
    vcx.simulate_keystrokes("end");
    settle_ui(&mut vcx);
    vcx.simulate_input(" DIAG_TRIGGER");
    wait_ui(&mut vcx, "astral incremental didChange diag", |_| {
        rt.lsp()
            .cached_workspace_counts(std::slice::from_ref(&ws))
            .errors
            == 1
    });

    vcx.dispatch_action(GoToDefinition);
    wait_ui(&mut vcx, "utf16 definition target tab", |v| {
        state.read_with(v, |s, _| {
            s.editor_tabs.iter().any(|t| t.title == "utf16_def.ts")
        })
    });
    rt.lsp().shutdown_all_blocking();
}

fn run_fixture_lsp_server() {
    let (stdin, stdout) = (std::io::stdin(), std::io::stdout());
    let (mut reader, mut writer) = (BufReader::new(stdin.lock()), stdout.lock());
    let mut docs: HashMap<String, String> = HashMap::new();
    let (slow_init, incremental) = (
        std::path::Path::new(".slow_init").exists(),
        std::path::Path::new(".incremental").exists(),
    );
    while let Some(msg) = read_lsp_frame(&mut reader) {
        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id").cloned();
        match method {
            Some("initialize") => {
                if slow_init {
                    std::thread::sleep(Duration::from_millis(200));
                }
                write_lsp_reply(
                    &mut writer,
                    id,
                    json!({
                        "capabilities": { "textDocumentSync": if incremental { 2 } else { 1 }, "definitionProvider": true, "hoverProvider": true }
                    }),
                );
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
                if let (Some(uri), Some(change)) = (
                    msg.pointer("/params/textDocument/uri")
                        .and_then(Value::as_str),
                    msg.pointer("/params/contentChanges/0"),
                ) {
                    let key = canonical_uri_key(&uri.parse().unwrap());
                    let repl = change.get("text").and_then(Value::as_str).unwrap_or("");
                    let updated = change.get("range").map_or_else(
                        || repl.to_owned(),
                        |r| {
                            apply_utf16_change(
                                docs.get(&key).map(String::as_str).unwrap_or(""),
                                r,
                                repl,
                            )
                        },
                    );
                    docs.insert(key, updated.clone());
                    if updated.contains("DIAG_TRIGGER") {
                        let start_u16 = updated
                            .lines()
                            .next()
                            .and_then(|l| l.find("DIAG_TRIGGER"))
                            .map(|b| updated.lines().next().unwrap()[..b].encode_utf16().count())
                            .unwrap_or(0) as u64;
                        write_lsp_msg(
                            &mut writer,
                            &json!({
                                "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
                                "params": { "uri": uri, "diagnostics": [{
                                    "range": { "start": { "line": 0, "character": start_u16 }, "end": { "line": 0, "character": start_u16 + 5 } },
                                    "severity": 1, "message": "fixture-diag"
                                }]}
                            }),
                        );
                    }
                }
            }
            Some("textDocument/definition") => {
                let uri = msg
                    .pointer("/params/textDocument/uri")
                    .and_then(Value::as_str)
                    .unwrap_or("file:///unknown");
                let line = msg
                    .pointer("/params/position/line")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let ch = msg
                    .pointer("/params/position/character")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let disk_text = uri
                    .parse::<lsp_types::Uri>()
                    .ok()
                    .and_then(|u| sage_lsp::uri_to_path(&u).ok())
                    .and_then(|p| std::fs::read_to_string(p).ok());
                let doc_text = docs
                    .get(&canonical_uri_key(&uri.parse().unwrap()))
                    .map(String::as_str)
                    .or(disk_text.as_deref());
                let line_str = doc_text
                    .and_then(|t| t.lines().nth(line as usize))
                    .unwrap_or("");
                let utf16_ok =
                    !line_str.contains('🦀') || ch as usize == line_str.encode_utf16().count();
                let target_uri = if utf16_ok {
                    doc_text
                        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("// DEF_TARGET:")))
                        .unwrap_or(uri)
                        .trim()
                } else {
                    uri
                };
                write_lsp_reply(
                    &mut writer,
                    id,
                    json!([{
                        "targetUri": target_uri,
                        "targetRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } },
                        "targetSelectionRange": { "start": { "line": 0, "character": 0 }, "end": { "line": 0, "character": 1 } }
                    }]),
                );
            }
            Some("shutdown") => write_lsp_reply(&mut writer, id, Value::Null),
            Some("exit") => break,
            _ if id.is_some() => write_lsp_reply(&mut writer, id, Value::Null),
            _ => {}
        }
    }
}

fn apply_utf16_change(old: &str, range: &Value, repl: &str) -> String {
    let utf16_to_byte = |line: u64, ch: u64| -> usize {
        let mut byte_off = 0usize;
        for (cur_line, seg) in old.split_inclusive('\n').enumerate() {
            if cur_line as u64 == line {
                let mut u16 = 0u64;
                for (i, c) in seg.char_indices() {
                    if u16 >= ch {
                        return byte_off + i;
                    }
                    u16 += c.len_utf16() as u64;
                }
                return byte_off + seg.len();
            }
            byte_off += seg.len();
        }
        old.len()
    };
    let s = utf16_to_byte(
        range
            .pointer("/start/line")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        range
            .pointer("/start/character")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    );
    let e = utf16_to_byte(
        range
            .pointer("/end/line")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        range
            .pointer("/end/character")
            .and_then(Value::as_u64)
            .unwrap_or(0),
    );
    format!("{}{repl}{}", &old[..s], &old[e..])
}

fn write_lsp_reply(writer: &mut impl Write, id: Option<Value>, result: Value) {
    write_lsp_msg(
        writer,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    );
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
