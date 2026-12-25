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
