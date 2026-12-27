use std::path::PathBuf;

use lsp_types::{Diagnostic, DiagnosticSeverity, Position, Range};
use sage_lsp::{
    DiagnosticSource, DiagnosticsStore, MAX_DIAGNOSTICS_PER_FILE, MAX_DIAGNOSTICS_PER_WORKSPACE,
    ServerId, parse_biome_json, parse_clippy_json, parse_oxlint_json, parse_ruff_json, path_to_uri,
};

fn ws_root() -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(r"C:\sage_diag_test_ws")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/tmp/sage_diag_test_ws")
    }
}

fn make_diag(line: u32, sev: DiagnosticSeverity, msg: &str) -> Diagnostic {
    Diagnostic {
        range: Range::new(Position::new(line, 0), Position::new(line, 4)),
        severity: Some(sev),
        message: msg.to_owned(),
        ..Default::default()
    }
}

#[test]
fn diagnostics_store_enforces_per_file_and_workspace_caps() {
    let store = DiagnosticsStore::new();
    let ws = ws_root();

    let file0 = path_to_uri(&ws.join("f0.rs")).expect("uri");
    let mut many = Vec::new();
    for i in 0..600u32 {
        many.push(make_diag(i, DiagnosticSeverity::HINT, "hint"));
    }
    many.push(make_diag(999, DiagnosticSeverity::ERROR, "err"));
    store.replace_file_diagnostics(
        &ws,
        &file0,
        DiagnosticSource::Lsp(ServerId::RustAnalyzer),
        many,
    );

    let got0 = store.file_diagnostics(&ws, &file0);
    assert_eq!(got0.len(), MAX_DIAGNOSTICS_PER_FILE);
    assert_eq!(
        got0[0].diagnostic.severity,
        Some(DiagnosticSeverity::ERROR),
        "higher-severity diagnostics must survive truncation"
    );

    for f_idx in 1..10u32 {
        let uri = path_to_uri(&ws.join(format!("f{f_idx}.rs"))).expect("uri");
        let diags: Vec<Diagnostic> = (0..250u32)
            .map(|i| make_diag(i, DiagnosticSeverity::WARNING, "warn"))
            .collect();
        store.replace_file_diagnostics(
            &ws,
            &uri,
            DiagnosticSource::Lsp(ServerId::RustAnalyzer),
            diags,
        );
    }

    let ws_diags = store.workspace_diagnostics(&ws);
    assert_eq!(ws_diags.len(), MAX_DIAGNOSTICS_PER_WORKSPACE);
    assert_eq!(
        store.stored_workspace_count(&ws),
        MAX_DIAGNOSTICS_PER_WORKSPACE
    );

    // f0 held 1 ERROR + 499 HINTs; eviction dropped the 499 HINTs + 251 WARNINGs first,
    // so clearing f0 leaves 1,999 WARNINGs (not 2,000 from unbounded storage).
    store.clear_source_for_file(&ws, &file0, DiagnosticSource::Lsp(ServerId::RustAnalyzer));
    assert_eq!(store.stored_workspace_count(&ws), 1_999);
    assert_eq!(store.workspace_diagnostics(&ws).len(), 1_999);

    // Open-file diagnostics survive eviction ahead of non-open files even when lower severity.
    let open_uri = path_to_uri(&ws.join("open.rs")).expect("uri");
    store.set_file_open(&ws, &open_uri, true);
    store.replace_file_diagnostics(
        &ws,
        &open_uri,
        DiagnosticSource::Lsp(ServerId::RustAnalyzer),
        vec![make_diag(0, DiagnosticSeverity::HINT, "open-hint")],
    );
    for extra in 10..15u32 {
        let uri = path_to_uri(&ws.join(format!("extra{extra}.rs"))).expect("uri");
        let diags: Vec<Diagnostic> = (0..250u32)
            .map(|i| make_diag(i, DiagnosticSeverity::ERROR, "err"))
            .collect();
        store.replace_file_diagnostics(
            &ws,
            &uri,
            DiagnosticSource::Lsp(ServerId::RustAnalyzer),
            diags,
        );
    }
    assert!(store.stored_workspace_count(&ws) <= MAX_DIAGNOSTICS_PER_WORKSPACE);
    assert_eq!(store.file_diagnostics(&ws, &open_uri).len(), 1);
}

#[test]
fn diagnostics_store_isolates_lsp_and_lint_sources() {
    let store = DiagnosticsStore::new();
    let ws = ws_root();
    let file = path_to_uri(&ws.join("app.py")).expect("uri");

    let rev1 = store.replace_file_diagnostics(
        &ws,
        &file,
        DiagnosticSource::Lsp(ServerId::Ruff),
        vec![make_diag(1, DiagnosticSeverity::ERROR, "lsp-err")],
    );
    let rev2 = store.replace_file_diagnostics(
        &ws,
        &file,
        DiagnosticSource::Lint(ServerId::Ruff),
        vec![make_diag(2, DiagnosticSeverity::WARNING, "lint-warn")],
    );
    assert!(rev2 > rev1);
    assert_eq!(store.file_diagnostics(&ws, &file).len(), 2);

    // Clearing lint source must leave LSP diagnostics intact.
    let rev3 = store.clear_source_for_file(&ws, &file, DiagnosticSource::Lint(ServerId::Ruff));
    assert!(rev3 > rev2);
    let remaining = store.file_diagnostics(&ws, &file);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].diagnostic.message, "lsp-err");
    assert_eq!(remaining[0].source, DiagnosticSource::Lsp(ServerId::Ruff));
}

#[test]
fn cli_linter_json_parsers_decode_diagnostics_table() {
    let ws = ws_root();

    let ruff_json = br#"[{"code":"F401","message":"unused import","filename":"src/a.py","location":{"row":2,"column":8},"end_location":{"row":2,"column":10}}]"#;
    let ruff = parse_ruff_json(ruff_json, &ws).expect("ruff");
    assert_eq!(ruff.len(), 1);
    assert_eq!(ruff[0].1.range.start, Position::new(1, 7));
    assert_eq!(ruff[0].1.message, "unused import");

    let oxlint_json = br#"{"diagnostics":[{"message":"no-debugger","code":"eslint(no-debugger)","severity":"error","filename":"src/a.ts","labels":[{"span":{"line":3,"column":5,"length":8}}]}]}"#;
    let oxlint = parse_oxlint_json(oxlint_json, &ws).expect("oxlint");
    assert_eq!(oxlint.len(), 1);
    assert_eq!(oxlint[0].1.severity, Some(DiagnosticSeverity::ERROR));
    assert_eq!(oxlint[0].1.range.start, Position::new(2, 4));
    assert_eq!(oxlint[0].1.range.end, Position::new(2, 12));

    let biome_json = br#"{"diagnostics":[{"category":"lint/suspicious/noDebugger","severity":"warning","description":"avoid debugger","location":{"path":{"file":"src/b.ts"},"span":[7,15],"sourceCode":"let x;\ndebugger;"}}]}"#;
    let biome = parse_biome_json(biome_json, &ws).expect("biome");
    assert_eq!(biome.len(), 1);
    assert_eq!(biome[0].1.range.start, Position::new(1, 0));
    assert_eq!(biome[0].1.range.end, Position::new(1, 8));

    let biome26_json = br#"{"diagnostics":[{"category":"lint/suspicious/noDebugger","severity":"error","description":"Unexpected debugger statement.","location":{"path":"src/a.ts","start":{"line":1,"column":18},"end":{"line":1,"column":26}}}]}"#;
    let biome26 = parse_biome_json(biome26_json, &ws).expect("biome 2.6");
    assert_eq!(biome26.len(), 1);
    assert_eq!(biome26[0].1.severity, Some(DiagnosticSeverity::ERROR));
    assert_eq!(biome26[0].1.range.start, Position::new(0, 17));
    assert_eq!(biome26[0].1.range.end, Position::new(0, 25));

    // Astral emoji line: 1-based Unicode char columns in Ruff/Clippy must convert to UTF-16.
    let tmp = std::env::temp_dir().join(format!("sage_lint_utf16_{}", std::process::id()));
    std::fs::create_dir_all(tmp.join("src")).unwrap();
    std::fs::write(tmp.join("src/emoji.py"), "x = \"🦀\"; unused_val\n").unwrap();
    std::fs::write(tmp.join("src/emoji.rs"), "let s = \"🦀\"; bad();\n").unwrap();
    let ruff_emoji = br#"[{"code":"F841","message":"unused","filename":"src/emoji.py","location":{"row":1,"column":10},"end_location":{"row":1,"column":20}}]"#;
    let ruff_u16 = parse_ruff_json(ruff_emoji, &tmp).expect("ruff emoji");
    assert_eq!(ruff_u16[0].1.range.start, Position::new(0, 10));
    assert_eq!(ruff_u16[0].1.range.end, Position::new(0, 20));
    let clippy_emoji = br#"{"reason":"compiler-message","message":{"code":{"code":"E"},"level":"warning","message":"bad","spans":[{"file_name":"src/emoji.rs","is_primary":true,"line_start":1,"line_end":1,"column_start":14,"column_end":19}]}}"#;
    let clippy_u16 = parse_clippy_json(clippy_emoji, &tmp).expect("clippy emoji");
    assert_eq!(clippy_u16[0].1.range.start, Position::new(0, 14));
    assert_eq!(clippy_u16[0].1.range.end, Position::new(0, 19));
    let _ = std::fs::remove_dir_all(&tmp);

    let clippy_ndjson = concat!(
        r#"{"reason":"compiler-artifact","target":{"name":"app"}}"#,
        "\n",
        r#"{"reason":"compiler-message","message":{"code":{"code":"clippy::unwrap_used"},"level":"warning","message":"used unwrap","spans":[{"file_name":"src/lib.rs","is_primary":true,"line_start":10,"line_end":10,"column_start":12,"column_end":20}]}}"#,
        "\n"
    );
    let clippy = parse_clippy_json(clippy_ndjson.as_bytes(), &ws).expect("clippy");
    assert_eq!(clippy.len(), 1);
    assert_eq!(clippy[0].1.severity, Some(DiagnosticSeverity::WARNING));
    assert_eq!(clippy[0].1.range.start, Position::new(9, 11));
}

#[test]
fn linter_mode_and_project_opt_in_gate() {
    use sage_lsp::{LspActivationMode, LspManager, LspManagerConfig, spec_for};

    assert!(spec_for(ServerId::CargoClippy).requires_project_opt_in);
    assert!(!spec_for(ServerId::Ruff).requires_project_opt_in);
    assert!(!LspActivationMode::OnDemand.allows_lint());
    assert!(!LspActivationMode::Off.allows_lint());
    assert!(LspActivationMode::LintOnly.allows_lint());
    assert!(LspActivationMode::Auto.allows_lint());

    let ws_a = ws_root().join("proj_a");
    let ws_b = ws_root().join("proj_b");
    let mgr = LspManager::new(LspManagerConfig::default());

    // OnDemand runs 0 linters by default.
    for tool in [
        ServerId::Ruff,
        ServerId::Oxlint,
        ServerId::Biome,
        ServerId::CargoClippy,
    ] {
        assert!(!mgr.can_run_linter(&ws_a, tool, LspActivationMode::OnDemand));
    }

    // Auto and LintOnly allow non-build linters, but block cargo clippy until per-project opt-in.
    for mode in [LspActivationMode::LintOnly, LspActivationMode::Auto] {
        assert!(mgr.can_run_linter(&ws_a, ServerId::Ruff, mode));
        assert!(mgr.can_run_linter(&ws_a, ServerId::Oxlint, mode));
        assert!(!mgr.can_run_linter(&ws_a, ServerId::CargoClippy, mode));
    }

    // Opting in for proj_a enables cargo clippy in OnDemand, LintOnly, and Auto for proj_a only.
    mgr.set_project_tool_enabled(&ws_a, ServerId::CargoClippy, true);
    assert!(mgr.can_run_linter(&ws_a, ServerId::CargoClippy, LspActivationMode::OnDemand));
    assert!(mgr.can_run_linter(&ws_a, ServerId::CargoClippy, LspActivationMode::Auto));
    assert!(mgr.can_run_linter(&ws_a, ServerId::CargoClippy, LspActivationMode::LintOnly));
    assert!(!mgr.can_run_linter(&ws_b, ServerId::CargoClippy, LspActivationMode::Auto));
    assert!(!mgr.can_run_linter(&ws_a, ServerId::CargoClippy, LspActivationMode::Off));
    assert!(!mgr.can_run_linter(&ws_a, ServerId::Ruff, LspActivationMode::Off));

    // Disabling cargo clippy clears its project opt-in so re-enabling does not resume running.
    mgr.set_server_override(ServerId::CargoClippy, None, false);
    mgr.set_server_override(ServerId::CargoClippy, None, true);
    assert!(!mgr.can_run_linter(&ws_a, ServerId::CargoClippy, LspActivationMode::OnDemand));
    assert!(!mgr.can_run_linter(&ws_a, ServerId::CargoClippy, LspActivationMode::Auto));

    // In OnDemand, enabling oxlint for proj_a permits only proj_a's oxlint.
    mgr.set_project_tool_enabled(&ws_a, ServerId::Oxlint, true);
    assert!(mgr.can_run_linter(&ws_a, ServerId::Oxlint, LspActivationMode::OnDemand));
    assert!(!mgr.can_run_linter(&ws_b, ServerId::Oxlint, LspActivationMode::OnDemand));
}
