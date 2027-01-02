use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{
    AppContext as _, Entity, KeyDownEvent, Keystroke, Modifiers, MouseButton, TestAppContext,
    VisualContext as _, VisualTestContext, px, size,
};
use gpui_base::input::{CodeActionItem, GoToDefinition, RopeExt as _, ShowCompletions};
use lsp_types::{Diagnostic, DiagnosticSeverity, Position, Range};
use sage_domain::chat::WorkbenchWindowMode as WinMode;
use sage_domain::resource::ResourceRef;
use sage_gpui_core::runtime::{
    BackendRuntime, MAX_PROBLEMS_ROWS, ProblemScopeFilter as Scope, ProblemSeverityFilter as Sev,
    filter_diagnostics, resolve_problem_resource,
};
use sage_gpui_core::state::{SideCommand, WorkbenchState};
use sage_gpui_editor::editor::symbols::{MAX_SYMBOL_INPUT_BYTES, document_symbols};
use sage_gpui_shell::shell::WorkbenchView;
use sage_lsp::{
    ArchiveFormat, DiagnosticSource, DiagnosticsStore, LspActivationMode as Mode, LspDownloadSpec,
    LspError::*, LspManager, LspManagerConfig, ServerId as Srv, ServerOverride, canonical_uri_key,
    parse_oxlint_json, path_to_uri,
};
use sage_test_support::TestTempDir;
use sage_workbench_store::SettingsStore;
use serde_json::{Value, json};

const BODY: &str = "code-tab-editor-body";
fn report(s: &str) {
    let _ = writeln!(std::io::stdout(), "{s}");
}

fn main() {
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--stdio" if Path::new(".stand_in").exists() => stand_in(),
            "--version" => stand_in(),
            "--fixture-lsp" | "--stdio" | "server" => return run_fixture_lsp_server(),
            "--message-format=json" => return drop(std::fs::write(".clippy_ran", "1")),
            "--output-format=json" => {
                let out = br#"[{"code":"F841","message":"unused","filename":"src/astral.py","location":{"row":1,"column":10},"end_location":{"row":1,"column":20}}]
"#;
                return drop(Write::write_all(&mut std::io::stdout(), out));
            }
            _ => {}
        }
    }
    let mut n = 0usize;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    macro_rules! run {
        (@one $e:expr, $f:ident) => {{ $e; report(concat!("test ", stringify!($f), " ... ok")); n += 1; }};
        (async $r:expr, $f:ident) => { run!(@one $r.block_on($f()), $f); };
        ($($f:ident),+ $(,)?) => { $( run!(@one $f(), $f); )+ };
    }
    run!(
        contract_settings_modes_and_overrides,
        contract_problems_filtering_cap_and_jump_resolution,
        contract_tree_sitter_symbols_and_size_cap
    );
    run!(async rt, contract_on_demand_default_and_lifecycle);
    run!(
        contract_gpui_server_stopped_auto_mode_and_external_definitions,
        contract_linter_mode_opt_in_and_stale_open_doc_ttl,
        contract_on_demand_single_server_start_keeps_other_tabs_unspawned,
        contract_utf16_astral_positions_and_squiggles,
        contract_completion_knows_the_text_just_typed,
        contract_squiggles_wait_for_the_text_and_move_with_it,
        contract_stand_in_is_not_installed_and_offers_install,
        contract_redraws_leave_the_server_alone_until_the_project_returns,
        contract_unsaved_tab_is_sent_again_when_the_editor_returns,
    );
    let msg =
        format!("\ntest result: ok. {n} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
    report(&msg);
}

fn stand_in() {
    let _ = writeln!(std::io::stderr(), "error: the component is missing");
    std::process::exit(1);
}
fn exe_str() -> String {
    std::env::current_exe().unwrap().to_string_lossy().into()
}
fn write_file(p: &Path, s: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, s).unwrap();
}
fn wait_until(label: &str, mut cond: impl FnMut() -> bool) {
    let dl = Instant::now() + Duration::from_secs(5);
    while !cond() {
        assert!(Instant::now() < dl, "timed out: {label}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn has_live(rt: &BackendRuntime, id: Srv, docs: Option<usize>) -> bool {
    let live = rt.lsp().live_servers_sync();
    live.iter()
        .any(|s| s.key.server_id == id && docs.is_none_or(|d| s.open_documents == d))
}

fn contract_settings_modes_and_overrides() {
    let dir = TestTempDir::new("sage-lsp-settings");
    let store = SettingsStore::open(&dir.join("settings.db")).unwrap();
    assert_eq!(store.lsp_activation_mode(None), "onDemand");
    for m in ["off", "lintOnly", "auto"] {
        let map = BTreeMap::from([("editor.lsp.mode".into(), json!(m))]);
        store.set_editor_settings(&map).unwrap();
        assert_eq!(store.lsp_activation_mode(None), m);
    }
    let (k, lo, ra) = ("editor.lsp.mode", json!("lintOnly"), "rust-analyzer");
    store
        .set_project_editor_setting("proj-1", k, Some(&lo))
        .unwrap();
    assert_eq!(store.lsp_activation_mode(Some("proj-1")), "lintOnly");
    store
        .set_lsp_server_override(ra, Some("/custom/ra"), false)
        .unwrap();
    let ov = store.lsp_server_overrides().unwrap();
    assert_eq!(ov.get(ra), Some(&(Some("/custom/ra".into()), false)));
    store.clear_lsp_server_override(ra).unwrap();
    assert!(store.lsp_server_overrides().unwrap().is_empty());

    let rt = BackendRuntime::open_in(dir.join("rt")).unwrap();
    let (lsp, exe) = (rt.lsp(), std::env::current_exe().unwrap());
    let (exe_s, ws, vts) = (exe_str(), dir.join("ws_live"), Srv::Vtsls);
    assert_eq!(lsp.mode_for_project(None), Mode::OnDemand);
    std::fs::create_dir_all(&ws).unwrap();
    lsp.set_server_override(vts, Some(&exe_s), true).unwrap();
    let e = lsp.server_status_for(Some(&ws), vts);
    assert!(e.installed_path.as_deref() == Some(exe.as_path()) && e.enabled);
    lsp.start_server_async(ws.clone(), vts, Mode::OnDemand, true, false);
    wait_until("live start", || {
        lsp.server_status_for(Some(&ws), vts).running
    });
    lsp.set_server_override(vts, Some(&exe_s), false).unwrap();
    wait_until("disable stop", || lsp.live_servers_sync().is_empty());
    let fut = lsp.manager().ensure_server(&ws, vts, Mode::OnDemand, true);
    let res = rt.tokio_handle().block_on(fut);
    assert!(matches!(res, Err(ServerDisabled { .. })));
    lsp.clear_server_override(vts).unwrap();
    lsp.shutdown_all_blocking();
}

fn contract_problems_filtering_cap_and_jump_resolution() {
    let dir = TestTempDir::new("sage-lsp-problems");
    let ws = dir.join("workspace");
    let (fa, fb) = (ws.join("src/a.rs"), ws.join("src/b.rs"));
    write_file(&fa, "fn a() {}\n");
    write_file(&fb, "fn b() {}\n");
    let store = DiagnosticsStore::new();
    let (ua, ub) = (path_to_uri(&fa).unwrap(), path_to_uri(&fb).unwrap());
    let mk = |ln, sev, msg: &str| {
        let r = Range::new(Position::new(ln, 0), Position::new(ln, 1));
        let mut d = Diagnostic::new_simple(r, msg.into());
        d.severity = Some(sev);
        d
    };
    let err = DiagnosticSeverity::ERROR;
    let many: Vec<_> = (0..550).map(|i| mk(i, err, &format!("err {i}"))).collect();
    let src = DiagnosticSource::Lsp(Srv::RustAnalyzer);
    store.replace_file_diagnostics(&ws, &ua, src, many);
    let warn = vec![mk(0, DiagnosticSeverity::WARNING, "warn b")];
    store.replace_file_diagnostics(&ws, &ub, src, warn);
    let all = store.workspace_diagnostics(&ws);
    let filt = |sev, sc, k| filter_diagnostics(all.clone(), sev, sc, k).len();
    assert_eq!(filt(Sev::All, Scope::Workspace, None), MAX_PROBLEMS_ROWS);
    assert_eq!(filt(Sev::Warnings, Scope::Workspace, None), 1);
    let kb = canonical_uri_key(&ub);
    assert_eq!(filt(Sev::Warnings, Scope::CurrentFile, Some(&kb)), 1);
    let res = resolve_problem_resource(&[("root-1".into(), ws.clone())], &ua).unwrap();
    assert!(res.root_id == "root-1" && res.relative_path == "src/a.rs");
}

fn contract_tree_sitter_symbols_and_size_cap() {
    let chk = |p: &str, s: &str, exp: &[(&str, Option<&str>, usize)]| {
        let syms = document_symbols(s, p);
        let bad = syms
            .iter()
            .any(|s| matches!(s.name.as_str(), "commented_out" | "InString"));
        assert!(!bad);
        for &(n, k, d) in exp {
            let ok = syms
                .iter()
                .any(|s| s.name == n && k.is_none_or(|k| s.kind == k) && s.depth >= d);
            assert!(ok, "missing {n} in {p}: {syms:?}");
        }
    };
    let rs = "// fn commented_out() {}\nconst S: &str = \"struct InString {}\";\npub struct Widget { id: u32 }\nimpl Widget {\n    pub fn render(&self) {}\n}\n";
    let ts = "export interface User { id: string }\nexport function greet(u: User) {}\n";
    let py = "class Greeter:\n    def hello(self):\n        pass\n";
    let go = "type Config struct{}\nfunc Run() {}\n";
    let rs_exp = &[("Widget", None, 0), ("render", None, 1)];
    let ts_exp = &[
        ("User", Some("interface"), 0),
        ("greet", Some("function"), 0),
    ];
    let py_exp = &[("Greeter", Some("class"), 0), ("hello", None, 1)];
    let go_exp = &[("Config", None, 0), ("Run", Some("function"), 0)];
    chk("src/widget.rs", rs, rs_exp);
    chk("src/user.ts", ts, ts_exp);
    chk("app.py", py, py_exp);
    chk("main.go", go, go_exp);
    let huge = "fn f() {}\n".repeat((MAX_SYMBOL_INPUT_BYTES / 10) + 50);
    assert!(huge.len() > MAX_SYMBOL_INPUT_BYTES && document_symbols(&huge, "huge.rs").is_empty());
}

async fn contract_on_demand_default_and_lifecycle() {
    let dir = TestTempDir::new("sage-lsp-lifecycle");
    std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
    let (d1, d2) = (Duration::from_secs(60), Duration::from_millis(80));
    let program = std::env::current_exe().unwrap();
    let ov = ServerOverride {
        program,
        args: vec!["--fixture-lsp".into()],
        init_options: None,
    };
    let cfg = LspManagerConfig {
        last_tab_idle_ttl: d1,
        editor_leave_sleep_ttl: d2,
        overrides: [(Srv::RustAnalyzer, ov)].into(),
        ..Default::default()
    };
    let mgr = LspManager::new(cfg);
    let ens = |m, u| mgr.ensure_server(dir.path(), Srv::RustAnalyzer, m, u);

    let xs = [
        (Mode::OnDemand, false),
        (Mode::Off, true),
        (Mode::LintOnly, true),
    ];
    for (m, u) in xs {
        let r = ens(m, u).await;
        assert!(matches!(
            r,
            Err(ActivationRequired { .. } | ServerDisabled { .. })
        ));
        assert!(mgr.live_servers().await.is_empty());
    }
    mgr.set_editor_active(true);
    ens(Mode::OnDemand, true).await.unwrap();
    assert_eq!(mgr.live_servers().await.len(), 1);
    mgr.set_editor_active(false);
    tokio::time::sleep(Duration::from_millis(120)).await;
    let reaped = mgr.reap_idle_servers().await;
    assert!(reaped == 1 && mgr.live_servers().await.is_empty());

    mgr.set_editor_active(true);
    ens(Mode::OnDemand, true).await.unwrap();
    mgr.shutdown_all().await;
    let dl = Instant::now() + Duration::from_secs(2);
    while !mgr.live_servers().await.is_empty() && Instant::now() < dl {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(mgr.live_servers().await.is_empty());
}

type Ctx2 = (TestTempDir, TestAppContext);
type Vcx = VisualTestContext;
type St = Entity<WorkbenchState>;
#[expect(dead_code, reason = "RAII")]
struct Ui(Ctx2, PathBuf, BackendRuntime, [String; 2], St, Vcx);
impl Drop for Ui {
    fn drop(&mut self) {
        self.2.lsp().shutdown_all_blocking();
    }
}
type Prep = (TestTempDir, PathBuf, BackendRuntime, [String; 2]);
impl Ui {
    fn prep(tag: &str, files: &[(&str, &str)], ovs: &[(Srv, bool, bool)]) -> Prep {
        let (dir, exe) = (TestTempDir::new(tag), exe_str());
        let ws = dir.join("repo");
        std::fs::create_dir_all(ws.join("src")).unwrap();
        for (rel, c) in files {
            write_file(&ws.join(rel), c);
        }
        let rt = BackendRuntime::open_in(dir.join("profile")).unwrap();
        for &(id, w, en) in ovs {
            let p = w.then_some(exe.as_str());
            rt.lsp().set_server_override(id, p, en).unwrap();
        }
        let proj = rt.create_project(&ws).unwrap().project.unwrap();
        (dir, ws, rt, [proj.id, proj.roots[0].id.clone()])
    }
    fn mount((dir, ws, rt, ids): Prep) -> Self {
        let mut cx = TestAppContext::single();
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_component::init(cx);
            sage_gpui_shell::shell::register_keybindings(cx);
        });
        let rt_c = rt.clone();
        let mut rx = rt.subscribe_runtime_events();
        let state = cx.new(|_| {
            let mut s = WorkbenchState::new(rt_c);
            (s.window_mode, s.overlay) = (WinMode::Editor, None);
            s
        });
        let weak = state.downgrade();
        cx.update(|app| {
            app.spawn(async move |cx| {
                while let Ok(ev) = rx.recv().await {
                    let alive = cx.update(|cx| {
                        weak.upgrade().is_some_and(|e| {
                            (
                                e.update(cx, |s, cx| s.handle_runtime_events(vec![ev], cx)),
                                true,
                            )
                                .1
                        })
                    });
                    if !alive {
                        break;
                    }
                }
            })
            .detach();
        });
        let shown = state.clone();
        let win = cx.add_window(move |w, cx| WorkbenchView::new(shown, w, cx));
        let vcx = VisualTestContext::from_window(win.into(), &cx);
        vcx.simulate_resize(size(px(1280.0), px(800.0)));
        let mut u = Self((dir, cx), ws, rt, ids, state, vcx);
        u.settle();
        u
    }
    fn set_cfg(rt: &BackendRuntime, pairs: &[(&str, &str)]) {
        let m = pairs.iter().map(|&(k, v)| (k.into(), v.into())).collect();
        rt.settings().set_editor_settings(&m).unwrap();
    }
    fn settle(&mut self) {
        self.5.executor().run_until_parked();
        let _ = self.5.refresh();
        self.5.executor().run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
        let _ = self.5.refresh();
    }
    fn wait(&mut self, label: &str, mut cond: impl FnMut(&mut Vcx) -> bool) {
        let dl = Instant::now() + Duration::from_secs(8);
        while Instant::now() < dl {
            self.settle();
            if cond(&mut self.5) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out waiting for: {label}");
    }
    fn wait_st(&mut self, label: &str, mut cond: impl FnMut(&WorkbenchState) -> bool) {
        let st = self.4.clone();
        self.wait(label, |v| st.read_with(v, |s, _| cond(s)));
    }
    fn wait_live(&mut self, label: &str, id: Srv, docs: Option<usize>) {
        let rt = self.2.clone();
        self.wait(label, |_| has_live(&rt, id, docs));
    }
    fn block<F: std::future::Future>(&self, f: F) -> F::Output {
        self.2.tokio_handle().block_on(f)
    }
    fn open(&mut self, rel: &str) {
        let r = self.3[1].clone();
        let res = ResourceRef {
            root_id: r,
            relative_path: rel.into(),
        };
        self.4.update(&mut self.5, |s, cx| {
            s.create_chat_in_project(&self.3[0], cx);
            s.window_mode = WinMode::Editor;
            s.open_file_tab(res, cx);
        });
        self.wait("editor body", |v| v.debug_bounds(BODY).is_some());
    }
    fn set_mode(&mut self, mode: WinMode) {
        self.4.update(&mut self.5, |s, cx| {
            s.window_mode = mode;
            cx.notify();
        });
        self.settle();
    }
    fn click(&mut self, sel: &'static str) {
        let c = self.5.debug_bounds(sel).expect(sel).center();
        let m = Modifiers::default();
        self.5.simulate_mouse_down(c, MouseButton::Left, m);
        self.5.simulate_mouse_up(c, MouseButton::Left, m);
        self.settle();
    }
    fn go_def(&mut self) {
        self.click(BODY);
        self.5.dispatch_action(GoToDefinition);
    }
    fn copy_body(&mut self) -> String {
        self.click(BODY);
        for k in ["secondary-a", "secondary-c"] {
            self.5.simulate_keystrokes(k);
            self.settle();
        }
        let cb = self.5.read_from_clipboard();
        cb.and_then(|i| i.text()).unwrap_or_default()
    }
}

fn contract_gpui_server_stopped_auto_mode_and_external_definitions() {
    let tmp = TestTempDir::new("sage-gpui-lsp-ext");
    let ext_f = tmp.join("external_stdlib/lib.ts");
    let ext_huge = tmp.join("external_stdlib/huge.d.ts");
    write_file(&ext_f, "export const stdlibVal = 42;\n");
    write_file(&ext_huge, &"x".repeat(2 * 1024 * 1024 + 64));
    let def = |p: &Path, d: &str| {
        format!(
            "// DEF_TARGET:{}\nconst {d};\n",
            path_to_uri(p).unwrap().as_str()
        )
    };

    let nm = &[(
        "node_modules/pkg/index.d.ts",
        "/* 🦀🦀 */ export type Pkg = string;\n",
    )];
    let mut u = Ui::mount(Ui::prep(
        "sage-gpui-lsp-e2e",
        nm,
        &[(Srv::Vtsls, true, true)],
    ));
    Ui::set_cfg(&u.2, &[("workbench.startupEditor", "none")]);
    u.4.update(&mut u.5, |s, _| s.show_startup_editor());
    let s1 = def(&ext_f, "a = 1");
    let s2 = def(&u.1.join("node_modules/pkg/index.d.ts"), "b = 2");
    let s3 = def(&ext_huge, "c = 3");
    for (r, s) in [("src/app.ts", s1), ("src/nm.ts", s2), ("src/huge.ts", s3)] {
        write_file(&u.1.join(r), &s);
    }

    u.open("src/app.ts");
    assert!(u.2.lsp().live_servers_sync().is_empty());
    let k = "editor.lsp.mode";
    u.4.update(&mut u.5, |s, cx| {
        s.save_editor_setting(k, "auto".into(), cx)
    });
    u.wait_live("auto mode starts server and opens doc", Srv::Vtsls, Some(1));

    u.2.lsp().stop_server_async(u.1.clone(), Srv::Vtsls);
    let rt = u.2.clone();
    u.wait("stopped", |_| rt.lsp().live_servers_sync().is_empty());
    u.2.lsp()
        .start_server_async(u.1.clone(), Srv::Vtsls, Mode::Auto, true, false);
    u.wait_live("restarted", Srv::Vtsls, Some(1));

    u.click(BODY);
    u.5.simulate_input("DIAG_TRIGGER ");
    let sl = [u.1.clone()];
    u.wait("diag", |_| {
        rt.lsp().cached_workspace_counts(&sl).errors == 1
    });

    let cases = [
        ("src/app.ts", "lib.ts", "stdlibVal", "code-tab-cursor-1-14"),
        (
            "src/nm.ts",
            "index.d.ts",
            "export type Pkg",
            "code-tab-cursor-1-12",
        ),
    ];
    for (rel, tab, snip, name) in cases {
        if rel != "src/app.ts" {
            u.open(rel);
        }
        u.go_def();
        u.wait_st(tab, |s| s.editor_tabs.iter().any(|t| t.title == tab));
        u.wait(name, |v| v.debug_bounds(name).is_some());
        let before = u.copy_body();
        assert!(before.contains(snip), "got: {before}");
        u.5.simulate_input("MUTATION");
        u.settle();
        assert_eq!(u.copy_body(), before, "{tab} must be read-only");
    }

    u.open("src/huge.ts");
    u.go_def();
    u.wait_st("2 MiB toast", |s| {
        let m = s.toasts.iter().any(|t| t.message.contains("2 MiB limit"));
        m && !s.editor_tabs.iter().any(|t| t.title == "huge.d.ts")
    });

    for sel in ["editor-status-lsp", "lsp-settings"] {
        u.wait(sel, |v| v.debug_bounds(sel).is_some());
        u.click(sel);
    }
    let ok = |s: &WorkbenchState| s.window_mode == WinMode::Surface && s.settings_page_open();
    u.wait_st("Surface Settings", ok);
    u.wait("languages", |v| {
        v.debug_bounds("settings-editor-languages-page").is_some()
    });
}

fn contract_linter_mode_opt_in_and_stale_open_doc_ttl() {
    let files = [
        ("src/lib.rs", "pub fn x() {}\n"),
        ("src/a.ts", "export const a = 1;\n"),
        (".slow_init", "1"),
    ];
    let ovs = &[(Srv::CargoClippy, true, true), (Srv::Vtsls, true, true)];
    let (dir, ws, rt, ids) = Ui::prep("sage-gpui-lsp-gate-and-ttl", &files, ovs);
    let (rs, mk) = (ws.join("src/lib.rs"), ws.join(".clippy_ran"));
    let (exe, lsp, cc) = (exe_str(), rt.lsp().clone(), Srv::CargoClippy);
    for (mode, act, exp, msg) in [
        (None, 0, false, "onDemand no clippy"),
        (None, 1, true, "opted-in clippy"),
        // 5062159421: turning clippy off clears project opt-in so re-enabling does not resume running.
        (None, 2, false, "re-enabled stays opted-out"),
        (Some("auto"), 0, false, "auto blocks clippy"),
        (None, 1, true, "opted-in clippy auto"),
        (Some("off"), 0, false, "off blocks linters"),
        (Some("auto"), 0, false, "off clears opt-in"),
    ] {
        if let Some(m) = mode {
            let v = json!(m);
            rt.settings()
                .set_project_editor_setting(&ids[0], "editor.lsp.mode", Some(&v))
                .unwrap();
        }
        if act == 1 {
            lsp.set_project_tool_enabled(ws.clone(), cc, true);
        }
        if act == 2 {
            lsp.set_server_override(cc, Some(&exe), false).unwrap();
            lsp.set_server_override(cc, Some(&exe), true).unwrap();
        }
        rt.tokio_handle()
            .block_on(lsp.run_linters_on_save(Some(&ids[0]), &ws, &rs));
        assert_eq!(mk.exists(), exp, "{msg}");
        if exp {
            let _ = std::fs::remove_file(&mk);
        }
    }

    let mut u = Ui::mount((dir, ws, rt, ids));
    u.open("src/a.ts");
    u.4.update(&mut u.5, |s, cx| {
        if let Some(id) = s.editor_tabs.first().map(|t| t.id.clone()) {
            s.close_editor_tab(&id, cx);
        }
    });
    u.wait_live("slow-init finished with 0 open docs", Srv::Vtsls, Some(0));
}

fn contract_on_demand_single_server_start_keeps_other_tabs_unspawned() {
    use Srv::*;
    let ovs = [
        (Ruff, false, false),
        (Basedpyright, true, true),
        (Vtsls, true, true),
    ];
    let (a, b) = (
        ("src/a.py", "x = 1\n"),
        ("src/app.ts", "export const a = 1;\n"),
    );
    let mut u = Ui::mount(Ui::prep("sage-gpui-lsp-12", &[a, b], &ovs));
    u.open("src/a.py");
    u.open("src/app.ts");
    assert!(u.2.lsp().live_servers_sync().is_empty());
    u.2.lsp()
        .start_server_async(u.1.clone(), Srv::Vtsls, Mode::OnDemand, true, false);
    let rt = u.2.clone();
    u.wait("only vtsls starts", |_| {
        let live = rt.lsp().live_servers_sync();
        live.len() == 1 && live[0].key.server_id == Srv::Vtsls && live[0].open_documents == 1
    });
    assert!(!has_live(&u.2, Srv::Basedpyright, None));

    let win = u.5.window_handle();
    let ev = win
        .downcast::<WorkbenchView>()
        .unwrap()
        .read_with(&u.5, |v, _| v.editor_view().clone())
        .unwrap();
    u.4.update(&mut u.5, |s, cx| {
        s.window_mode = WinMode::Surface;
        cx.notify();
    });
    ev.update(&mut u.5, |e, cx| e.sleep_clean_views(cx));
    u.wait_live("sleep closes open doc on vtsls", Srv::Vtsls, Some(0));
    u.4.update(&mut u.5, |s, cx| {
        s.window_mode = WinMode::Editor;
        cx.notify();
    });
    u.wait_live(
        "returning to editor re-opens doc on live vtsls in OnDemand",
        Srv::Vtsls,
        Some(1),
    );
    assert!(!has_live(&u.2, Srv::Basedpyright, None));
}

fn contract_utf16_astral_positions_and_squiggles() {
    let ext = TestTempDir::new("sage-gpui-lsp-utf16-ext");
    let target = ext.join("utf16_def.ts");
    write_file(&target, "export const ok = 1;\n");
    let tu = path_to_uri(&target).unwrap();
    let astral = format!("// \"🦀\" DIAG_HERE\n// DEF_TARGET:{}\n", tu.as_str());
    let f1 = (".incremental", "1");
    let f2 = ("src/astral.py", "x = \"🦀\"; unused_val\n");
    let ovs = &[(Srv::Vtsls, true, true), (Srv::Ruff, true, true)];
    let f3 = ("src/astral.ts", astral.as_str());
    let p = Ui::prep("sage-gpui-lsp-utf16", &[f1, f2, f3], ovs);
    let c1 = ("workbench.startupEditor", "none");
    let c2 = ("editor.lsp.mode", "auto");
    Ui::set_cfg(&p.2, &[c1, c2]);
    let mut u = Ui::mount(p);
    u.wait_st("repo roots", |s| !s.repositories.roots.is_empty());
    let win = u.5.window_handle();
    let view = win.downcast::<WorkbenchView>().unwrap();
    u.open("src/astral.ts");
    u.wait_live("astral file opened in LSP", Srv::Vtsls, Some(1));

    // 5060712388: rapid edit + immediate save (<150ms) flushes didChange before didSave.
    u.click(BODY);
    let _ = ["up", "up", "end"].map(|k| u.5.simulate_keystrokes(k));
    u.settle();
    u.5.simulate_input(" DIAG_TRIGGER");
    u.5.simulate_keystrokes("secondary-s");
    let ws = u.1.clone();
    let saved = |p: &Path| std::fs::read_to_string(p).is_ok_and(|s| s.contains("DIAG_TRIGGER"));
    u.wait("flush didChange", |_| saved(&ws.join(".last_saved")));
    let (rt, sl) = (u.2.clone(), [ws]);
    u.wait("diag", |_| {
        rt.lsp().cached_workspace_counts(&sl).errors == 1
    });

    let ev = view
        .read_with(&u.5, |v, _| v.editor_view().clone())
        .unwrap();
    let ed = ev
        .read_with(&u.5, |e, cx| e.active_editor_state(cx))
        .unwrap();
    let ed_c = ed.clone();
    u.wait("squiggle", |v| {
        ed_c.read_with(v, |e, _| e.diagnostics().is_some_and(|d| d.len() == 1))
    });
    ed.read_with(&u.5, |e, _| {
        let d = e.diagnostics().unwrap().iter().next().unwrap();
        let line0 = e.text().slice_line(0).to_string();
        let bs = line0.find("DIAG_TRIGGER").unwrap();
        let exp = (line0[..bs].chars().count() as u32, bs..(bs + 5));
        assert_eq!((d.diagnostic.range.start.character, d.range.clone()), exp);
    });

    ed.update_in(&mut u.5, |e, w, cx| {
        e.set_cursor_position(Position::new(1, 0), w, cx);
    });
    u.settle();
    assert_eq!(ed.read_with(&u.5, |e, _| e.cursor_position().line), 1);
    u.open("src/astral.py");
    u.wait_st("py tab", |s| {
        s.active_editor_file()
            .is_some_and(|(_, r)| r.relative_path == "src/astral.py")
    });
    u.wait("problems status", |v| {
        v.debug_bounds("editor-status-problems").is_some()
    });
    u.click("editor-status-problems");
    u.wait("problems panel", |v| {
        v.debug_bounds("panel-problems").is_some() && v.debug_bounds("problem-row-0").is_some()
    });
    u.click("problem-row-0");
    let st = u.4.clone();
    u.wait("jump to astral.ts", |v| {
        let is_ts = st.read_with(v, |s, _| {
            s.active_editor_file()
                .is_some_and(|(_, r)| r.relative_path == "src/astral.ts")
        });
        let line0 = ev
            .read_with(v, |e, cx| e.active_editor_state(cx))
            .is_some_and(|ed| ed.read_with(v, |e, _| e.cursor_position().line == 0));
        is_ts && line0
    });
    u.click(BODY);
    let _ = ["up", "up", "end"].map(|k| u.5.simulate_keystrokes(k));
    u.settle();

    u.5.dispatch_action(GoToDefinition);
    u.wait_st("utf16 def", |s| {
        s.editor_tabs.iter().any(|t| t.title == "utf16_def.ts")
    });
    u.open("src/astral.ts");
    u.click(BODY);

    u.5.dispatch_action(ShowCompletions);
    u.wait("completions", |v| {
        ed_c.read_with(v, |e, _| !e.completion_menu_state().items.is_empty())
    });
    ed.update_in(&mut u.5, |e, w, cx| {
        let item = e.completion_menu_state().items[0].clone();
        e.insert_completion(&item, 0..0, w, cx);
    });
    u.settle();
    let l0 = ed.read_with(&u.5, |e, _| e.text().slice_line(0).to_string());
    assert!(l0.contains("// \"🦀\" REPLACED_OK"));

    // 5060712375: multi-edit code action applies in reverse order; overlapping action is rejected.
    let prov = ed.read_with(&u.5, |e, _| e.lsp().code_action_providers[0].clone());
    let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (sc, ef, pf) = (slot.clone(), ed.clone(), prov.clone());
    let t =
        u.5.update_window(win, move |_, w, cx| pf.code_actions(ef, 0..1, w, cx))
            .unwrap();
    u.5.spawn(async move |_| *sc.lock().unwrap() = Some(t.await.unwrap()))
        .detach();
    u.wait("code actions", |_| slot.lock().unwrap().is_some());
    let actions = slot.lock().unwrap().take().unwrap();
    assert_eq!(actions.len(), 2);

    let txt = |u: &Ui| ed.read_with(&u.5, |e, _| e.text().to_string());
    let before = txt(&u);
    for i in [1, 0] {
        let (provider_id, action) = (prov.id(), actions[i].clone());
        let item = CodeActionItem {
            provider_id,
            action,
        };
        u.5.update_window(win, |_, w, cx| {
            ed.update(cx, |ed, cx| ed.perform_code_action(&item, w, cx))
        })
        .unwrap();
        u.settle();
        if i == 1 {
            assert_eq!(txt(&u), before, "overlap rejected");
        }
    }
    let full = txt(&u);
    assert!(full.starts_with("// TOP\n") && full.contains("FIXED"));
    assert!(!full.contains("DIAG_TRIGGER"));

    let py = u.1.join("src/astral.py");
    u.block(u.2.lsp().run_linters_on_save(Some(&u.3[0]), &u.1, &py));
    let ds = u.2.lsp().diagnostics();
    let py_diags = ds.file_diagnostics(&u.1, &path_to_uri(&py).unwrap());
    assert_eq!(py_diags.len(), 1);
    assert_eq!(py_diags[0].diagnostic.range.start, Position::new(0, 10));

    let ox_ts = u.1.join("src/ox_astral.ts");
    write_file(&ox_ts, "const s = \"🚀\"; debugger;\n");
    let ox_json = br#"{"diagnostics":[{"message":"no-debugger","code":"eslint(no-debugger)","severity":"error","filename":"src/ox_astral.ts","labels":[{"span":{"line":1,"column":16,"length":8}}]}]}"#;
    let ox = parse_oxlint_json(ox_json, &u.1).unwrap();
    assert_eq!(ox.len(), 1);
    assert_eq!(ox[0].0, path_to_uri(&ox_ts).unwrap());
    assert_eq!(ox[0].1.source.as_deref(), Some("oxlint"));
    assert_eq!(
        ox[0].1.range,
        Range::new(Position::new(0, 16), Position::new(0, 24))
    );
}

fn contract_completion_knows_the_text_just_typed() {
    let files = [
        (".incremental", "1"),
        ("src/typed.ts", "main();\n\n"),
        ("notes.txt", "notes\n"),
        ("src/refused.ts", "ACTIONS_FAIL\n"),
        ("src/lib.rs", "fn main() {}\n"),
    ];
    let p = Ui::prep(
        "sage-gpui-lsp-typed",
        &files,
        &[(Srv::Vtsls, true, true), (Srv::RustAnalyzer, false, false)],
    );
    Ui::set_cfg(&p.2, &[("editor.lsp.mode", "auto")]);
    let mut u = Ui::mount(p);
    u.open("src/typed.ts");
    u.wait_live("opened in LSP", Srv::Vtsls, Some(1));
    let win = u.5.window_handle().downcast::<WorkbenchView>().unwrap();
    let ev = win.read_with(&u.5, |v, _| v.editor_view().clone()).unwrap();
    let ed = ev
        .read_with(&u.5, |e, cx| e.active_editor_state(cx))
        .unwrap();
    let offered = |v: &mut Vcx| -> Vec<String> {
        ed.read_with(v, |e, _| {
            let menu = e.completion_menu_state();
            let items = menu.items.iter().filter(|_| menu.open);
            items.map(|i| i.label.clone()).collect()
        })
    };
    for (line, typed, text) in [
        (1, "Imp", "use x;\nmain();\nImp_KNOWN\n"),
        (1, "echo", "use x;\necho_KNOWNmain();\nImp_KNOWN\n"),
        (
            3,
            "d.Qu",
            "use x;\necho_KNOWNmain();\nImp_KNOWN\nd.Qu_KNOWN",
        ),
    ] {
        ed.update_in(&mut u.5, |e, w, cx| {
            e.set_cursor_position(Position::new(line, 0), w, cx);
        });
        u.5.simulate_input(typed);
        let want = [format!("{}_KNOWN", typed.trim_start_matches("d."))];
        u.wait(typed, |v| offered(v) == want);
        ed.read_with(&u.5, |e, _| {
            assert_eq!(e.completion_menu_state().items[0].documentation, None);
        });
        let mut enter = Keystroke::parse("enter").unwrap();
        enter.key_char = None;
        u.5.simulate_event(KeyDownEvent {
            keystroke: enter,
            is_held: false,
            prefer_character_input: false,
        });
        u.wait("the word is replaced", |v| {
            ed.read_with(v, |e, _| e.text().to_string()) == text
        });
    }
    ed.update_in(&mut u.5, |e, w, cx| {
        e.set_cursor_position(Position::new(3, 4), w, cx);
    });
    u.5.simulate_keystrokes("ctrl-space");
    u.wait("Ctrl+Space asks", |v| offered(v) == ["Qu_KNOWN"]);
    u.5.simulate_keystrokes("backspace");
    std::thread::sleep(Duration::from_millis(300));
    u.settle();
    assert!(offered(&mut u.5).is_empty());

    for (file, answer) in [
        ("src/typed.ts", "No code actions here."),
        ("notes.txt", "No code actions here."),
        ("src/refused.ts", "Code actions didn't load. Try again."),
        (
            "src/lib.rs",
            "No code actions: no language server is ready for this file.",
        ),
    ] {
        u.open(file);
        u.click(BODY);
        u.4.update(&mut u.5, |s, _| s.toasts.clear());
        u.5.simulate_keystrokes("secondary-.");
        u.wait_st("an answer without code actions", |s| {
            let mut words = s.toasts.iter().map(|toast| toast.message.to_string());
            words.any(|words| words == answer)
        });
    }
}

fn contract_squiggles_wait_for_the_text_and_move_with_it() {
    let files = [("src/marks.ts", "const a = 1;\nconst b = 2;\n")];
    let p = Ui::prep("sage-gpui-lsp-marks", &files, &[]);
    let mark = |line, from, to, severity| Diagnostic {
        range: Range::new(Position::new(line, from), Position::new(line, to)),
        severity,
        ..Default::default()
    };
    let marks = vec![
        mark(1, 6, 7, Some(DiagnosticSeverity::ERROR)),
        mark(0, 12, 12, None),
        mark(0, 6, 7, Some(DiagnosticSeverity::WARNING)),
    ];
    let uri = path_to_uri(&p.1.join("src/marks.ts")).unwrap();
    let source = DiagnosticSource::Lint(Srv::Oxlint);
    let store = p.2.lsp().diagnostics();
    store.replace_file_diagnostics(&p.1, &uri, source, marks);
    let mut u = Ui::mount(p);
    u.open("src/marks.ts");
    let win = u.5.window_handle().downcast::<WorkbenchView>().unwrap();
    let ev = win.read_with(&u.5, |v, _| v.editor_view().clone()).unwrap();
    let ed = ev
        .read_with(&u.5, |e, cx| e.active_editor_state(cx))
        .unwrap();
    let drawn = |v: &mut Vcx| -> Vec<_> {
        ed.read_with(v, |e, _| {
            let set = e.diagnostics().unwrap();
            set.iter().map(|d| d.range.clone()).collect()
        })
    };
    u.wait("known problems", |v| drawn(v) == [6..7, 11..12, 19..20]);
    u.click(BODY);
    ed.update_in(&mut u.5, |e, w, cx| {
        e.set_cursor_position(Position::new(0, 0), w, cx);
    });
    u.5.simulate_input("é");
    u.wait("moved along", |v| drawn(v) == [8..9, 13..14, 21..22]);
}

fn contract_redraws_leave_the_server_alone_until_the_project_returns() {
    let files = [
        ("src/a.ts", "const a = 1;\n"),
        ("src/b.ts", "const b = 2;\n"),
    ];
    let ovs = [(Srv::Vtsls, true, true)];
    let (dir, ws, rt, ids) = Ui::prep("sage-gpui-lsp-two-sides", &files, &ovs);
    Ui::set_cfg(&rt, &[("editor.lsp.mode", "auto")]);
    let away = dir.join("away");
    std::fs::create_dir_all(&away).unwrap();
    let away = rt.create_project(&away).unwrap().project.unwrap().id;
    let mut u = Ui::mount((dir, ws, rt, ids));
    u.open("src/a.ts");
    u.4.update(&mut u.5, |s, cx| {
        s.run_side_command(SideCommand::SplitRight, cx);
    });
    u.open("src/b.ts");
    u.wait_st("two sides", WorkbenchState::draws_both_editor_sides);
    u.wait_live("both files are open", Srv::Vtsls, Some(2));
    let lsp = u.2.lsp().clone();
    lsp.stop_server_async(u.1.clone(), Srv::Vtsls);
    u.wait("stopped", |_| lsp.live_servers_sync().is_empty());
    lsp.start_server_async(u.1.clone(), Srv::Vtsls, Mode::Auto, true, false);
    wait_until("started unseen", || has_live(&u.2, Srv::Vtsls, None));
    lsp.stop_server_async(u.1.clone(), Srv::Vtsls);
    wait_until("stopped unseen", || lsp.live_servers_sync().is_empty());
    for size in 14..24 {
        u.4.update(&mut u.5, |s, cx| {
            s.save_editor_setting("editor.fontSize", size.into(), cx)
        });
        u.settle();
    }
    let status = lsp.server_status_for(Some(&u.1), Srv::Vtsls);
    assert!(!status.running && !status.starting);
    let home = u.3[0].clone();
    for mode in [WinMode::Surface, WinMode::Editor] {
        u.set_mode(mode);
        for _ in 0..10 {
            u.settle();
        }
        assert!(
            lsp.live_servers_sync().is_empty(),
            "stopped by hand, started again"
        );
    }
    u.set_mode(WinMode::Surface);
    u.4.update(&mut u.5, |s, cx| s.create_chat_in_project(&away, cx));
    u.set_mode(WinMode::Editor);
    for mode in ["auto", "onDemand", "auto"] {
        u.4.update(&mut u.5, |s, cx| {
            s.save_editor_setting("editor.lsp.mode", mode.into(), cx)
        });
        for _ in 0..10 {
            u.settle();
        }
        assert!(
            lsp.live_servers_sync().is_empty(),
            "a hidden project started"
        );
    }
    u.4.update(&mut u.5, |s, cx| {
        s.create_chat_in_project(&home, cx);
        s.window_mode = WinMode::Editor;
    });
    u.wait_live("the project returned", Srv::Vtsls, Some(2));
}

fn contract_unsaved_tab_is_sent_again_when_the_editor_returns() {
    let p = Ui::prep(
        "sage-gpui-lsp-unsaved",
        &[("src/a.ts", "const a = 1;\n")],
        &[(Srv::Vtsls, true, true)],
    );
    Ui::set_cfg(&p.2, &[("editor.lsp.mode", "auto")]);
    let mut u = Ui::mount(p);
    u.open("src/a.ts");
    u.wait_live("open", Srv::Vtsls, Some(1));
    u.click(BODY);
    u.5.simulate_input("x");
    let lsp = u.2.lsp().clone();
    u.set_mode(WinMode::Agent);
    u.block(lsp.manager().stop_server(&u.1, Srv::Vtsls))
        .unwrap();
    u.wait("stopped", |_| lsp.live_servers_sync().is_empty());
    u.settle();
    u.set_mode(WinMode::Editor);
    u.wait_live("sent again", Srv::Vtsls, Some(1));
}

fn contract_stand_in_is_not_installed_and_offers_install() {
    let ovs = [Srv::Vtsls, Srv::RustAnalyzer, Srv::Ruff].map(|id| (id, true, true));
    let (dir, ws, rt, _) = Ui::prep("sage-gpui-lsp-stand-in", &[(".stand_in", "1")], &ovs);
    let lsp = rt.lsp();
    let status = |id| lsp.server_status_for(Some(&ws), id);
    let is_missing = |id| {
        let reason = status(id).start_error.unwrap_or_default();
        reason.contains("component is missing")
    };
    lsp.start_server_async(ws.clone(), Srv::Ruff, Mode::OnDemand, true, false);
    wait_until("a refused start is told", || {
        status(Srv::Ruff).start_error.is_some()
    });
    assert!(!status(Srv::Ruff).offers_install());
    lsp.refresh_installed_async(Some(&ws));
    wait_until("rust-analyzer is checked", || is_missing(Srv::RustAnalyzer));
    assert!(status(Srv::RustAnalyzer).offers_install());
    let refused = LspDownloadSpec {
        server_id: Srv::RustAnalyzer,
        url: "https://example.com/rust-analyzer.gz".into(),
        binary_name: "rust-analyzer".into(),
        expected_sha256: "0".repeat(64),
        expected_bytes: None,
        archive: ArchiveFormat::Gz,
    };
    lsp.start_download(refused).unwrap();
    wait_until("the refused download is told", || {
        let download = status(Srv::RustAnalyzer).download;
        download.is_some_and(|d| !d.downloading && d.error.is_some())
    });
    assert!(is_missing(Srv::RustAnalyzer) && status(Srv::RustAnalyzer).offers_install());
    assert!(!is_missing(Srv::Vtsls));
    lsp.start_server_async(ws.clone(), Srv::Vtsls, Mode::OnDemand, true, false);
    wait_until("the failed start is told", || is_missing(Srv::Vtsls));
    std::fs::remove_file(ws.join(".stand_in")).unwrap();
    lsp.start_server_async(ws.clone(), Srv::Vtsls, Mode::OnDemand, true, false);
    wait_until("it starts again", || status(Srv::Vtsls).running);
    assert_eq!(status(Srv::Vtsls).start_error, None);

    let managed = dir.join("profile/lsp/vtsls");
    write_file(&managed.join("vtsls"), "");
    assert!(lsp.begin_removal(Srv::Vtsls) && !lsp.begin_removal(Srv::Vtsls));
    lsp.start_server_async(ws.clone(), Srv::Vtsls, Mode::OnDemand, true, true);
    assert!(!status(Srv::Vtsls).starting && lsp.start_curated_install(Srv::Vtsls).is_err());
    lsp.finish_removal(Srv::Vtsls).unwrap();
    assert!(!managed.exists() && !status(Srv::Vtsls).is_removing);
    wait_until("it stopped", || !has_live(&rt, Srv::Vtsls, None));
    lsp.shutdown_all_blocking();
}

fn send_frame(w: &mut impl Write, s: &[u8]) {
    let _ = write!(w, "Content-Length: {}\r\n\r\n", s.len());
    let _ = (w.write_all(s), w.flush());
}
fn rjson(w: &mut impl Write, id: &Value, res: &str) {
    let b = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{res}}}"#);
    send_frame(w, b.as_bytes());
}
fn doc_key(uri: &str) -> String {
    canonical_uri_key(&uri.parse().unwrap())
}
fn u16_col(l0: &str, n: &str) -> u64 {
    l0.find(n).map_or(0, |b| l0[..b].encode_utf16().count()) as u64
}
fn pstr<'a>(v: &'a Value, p: &str, d: &'a str) -> &'a str {
    v.pointer(p).and_then(Value::as_str).unwrap_or(d)
}

fn run_fixture_lsp_server() {
    let (stdin, stdout) = (std::io::stdin(), std::io::stdout());
    let (mut rdr, mut w) = (BufReader::new(stdin.lock()), stdout.lock());
    let mut docs: HashMap<String, String> = HashMap::new();
    let slow = Path::new(".slow_init").exists();
    let inc = Path::new(".incremental").exists();
    let rng = |s, e| json!({"start":{"line":0,"character":s},"end":{"line":0,"character":e}});

    while let Some(msg) = read_lsp_frame(&mut rdr) {
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let uri = pstr(&msg, "/params/textDocument/uri", "file:///unknown");
        let doc = docs.get(&doc_key(uri));
        let line0 = doc.and_then(|d| d.lines().next()).unwrap_or("");
        match pstr(&msg, "/method", "") {
            "initialize" if Path::new(".stand_in").exists() => {
                let no =
                    json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"not now"}});
                send_frame(&mut w, no.to_string().as_bytes());
            }
            "initialize" => {
                if slow {
                    std::thread::sleep(Duration::from_millis(200));
                }
                let sync = if inc { 2 } else { 1 };
                let c = json!({"capabilities":{"textDocumentSync":sync,"definitionProvider":true,"hoverProvider":true,"completionProvider":{"triggerCharacters":["."]},"codeActionProvider":true}});
                rjson(&mut w, &id, &c.to_string());
            }
            "textDocument/didOpen" => {
                let t = pstr(&msg, "/params/textDocument/text", "");
                docs.insert(doc_key(uri), t.into());
            }
            "textDocument/didChange" => {
                if let Some(changes) = msg
                    .pointer("/params/contentChanges")
                    .and_then(|v| v.as_array())
                    && !changes.is_empty()
                {
                    let mut up = docs.get(&doc_key(uri)).cloned().unwrap_or_default();
                    for ch in changes {
                        let repl = ch["text"].as_str().unwrap_or("");
                        let r = ch.get("range");
                        up = r.map_or_else(|| repl.into(), |r| apply_utf16_change(&up, r, repl));
                    }
                    docs.insert(doc_key(uri), up.clone());
                    if up.contains("DIAG_TRIGGER") {
                        let s = u16_col(up.lines().next().unwrap_or(""), "DIAG_TRIGGER");
                        let diag =
                            json!({"range":rng(s, s + 5),"severity":1,"message":"fixture-diag"});
                        let n = json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":uri,"diagnostics":[diag]}});
                        send_frame(&mut w, n.to_string().as_bytes());
                    }
                }
            }
            "textDocument/didSave" => {
                if let Some(doc) = docs.get(&doc_key(uri)) {
                    let _ = std::fs::write(".last_saved", doc);
                }
            }
            "textDocument/completion" if doc.is_some_and(|d| d.contains("main();")) => {
                let pos = &msg["params"]["position"];
                let line = pos["line"].as_u64().unwrap_or(0) as usize;
                let caret = pos["character"].as_u64().unwrap_or(0) as usize;
                let text = doc.and_then(|d| d.lines().nth(line)).unwrap_or("");
                let before = text.get(..caret).unwrap_or("past_the_end");
                let word = before
                    .rsplit(|c: char| !c.is_alphanumeric())
                    .next()
                    .unwrap_or("");
                let imports =
                    (word == "Imp").then(|| json!([{"range":rng(0, 0),"newText":"use x;\n"}]));
                let c = json!([{"label": "unrelated"}, {"label": format!("{word}_KNOWN"), "additionalTextEdits": imports, "documentation": {"kind": "markdown", "value": "\n"}}]);
                rjson(&mut w, &id, &c.to_string());
            }
            "textDocument/completion" => {
                let s = u16_col(line0, "DIAG_HERE");
                let c = json!([{"label":"REPLACED_OK","textEdit":{"range":rng(s, s + 9),"newText":"REPLACED_OK"}}]);
                rjson(&mut w, &id, &c.to_string());
            }
            "textDocument/codeAction" if line0.contains("ACTIONS_FAIL") => {
                let error = json!({"jsonrpc":"2.0","id":id,"error":{"code":-32603,"message":"no"}});
                send_frame(&mut w, error.to_string().as_bytes());
            }
            "textDocument/codeAction" => {
                let s = u16_col(line0, "DIAG_TRIGGER");
                let ed = |a, b, t: &str| json!({"range":rng(a, b),"newText":t});
                let ca = json!([
                    {"title":"multi-edit-fix","edit":{"changes":{uri:[ed(0,0,"// TOP\n"),ed(s,s+12,"FIXED")]}}},
                    {"title":"overlapping-fix","edit":{"changes":{uri:[ed(0,5,"A"),ed(3,7,"B")]}}},
                    {"title":"does-nothing-here","command":{"title":"x","command":"x"}},
                    {"title":"move-to-new-file","edit":{"documentChanges":[
                        {"kind":"create","uri":"file:///new.ts"},
                        {"textDocument":{"uri":uri,"version":1},"edits":[ed(0,5,"")]},
                    ]}},
                ]);
                let ca = line0.contains("DIAG_TRIGGER").then_some(ca);
                rjson(&mut w, &id, &json!(ca).to_string());
            }
            "textDocument/definition" => {
                let pos = &msg["params"]["position"];
                let ln = pos["line"].as_u64().unwrap_or(0);
                let ch = pos["character"].as_u64().unwrap_or(0);
                let fp = uri
                    .parse()
                    .ok()
                    .and_then(|u| sage_lsp::uri_to_path(&u).ok());
                let disk = fp.and_then(|p| std::fs::read_to_string(p).ok());
                let doc = docs.get(&doc_key(uri)).map(String::as_str);
                let doc = doc.or(disk.as_deref());
                let lstr = doc.and_then(|t| t.lines().nth(ln as usize)).unwrap_or("");
                let ok = !lstr.contains('🦀') || ch as usize == lstr.encode_utf16().count();
                let def =
                    doc.and_then(|t| t.lines().find_map(|l| l.strip_prefix("// DEF_TARGET:")));
                let target = ok.then_some(def).flatten().map_or(uri, str::trim);
                let r = if target == uri {
                    rng(0, 1)
                } else {
                    rng(13, 14)
                };
                let res = json!([{"targetUri":target,"targetRange":r,"targetSelectionRange":r}]);
                rjson(&mut w, &id, &res.to_string());
            }
            "shutdown" => rjson(&mut w, &id, "null"),
            "exit" => break,
            _ if !id.is_null() => rjson(&mut w, &id, "null"),
            _ => {}
        }
    }
}

fn apply_utf16_change(old: &str, range: &Value, repl: &str) -> String {
    let off = |line: u64, ch: u64| -> usize {
        let mut byte_off = 0usize;
        for (cur, seg) in old.split_inclusive('\n').enumerate() {
            if cur as u64 == line {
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
    let u = |k: &str, f: &str| range[k][f].as_u64().unwrap_or(0);
    let pos = |k| off(u(k, "line"), u(k, "character"));
    format!("{}{repl}{}", &old[..pos("start")], &old[pos("end")..])
}

fn read_lsp_frame<R: BufRead>(reader: &mut R) -> Option<Value> {
    let (mut len, mut line) = (None, String::new());
    while reader.read_line(&mut line).ok()? > 0 && !line.trim().is_empty() {
        if let Some((k, v)) = line.trim().split_once(':')
            && k.trim().eq_ignore_ascii_case("content-length")
        {
            len = v.trim().parse().ok();
        }
        line.clear();
    }
    let mut buf = vec![0u8; len?];
    reader.read_exact(&mut buf).ok()?;
    serde_json::from_slice(&buf).ok()
}
