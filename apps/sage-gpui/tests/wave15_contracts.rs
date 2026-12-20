//! Wave 15 contract tests: terminal security/encoding/cwd/title contracts (A1, A2, A6, A13)
//! plus real-user regression contracts added across Wave 15 groups.

use std::path::Path;
use std::time::{Duration, Instant};

use alacritty_terminal::term::TermMode;
use gpui::Modifiers;
use sage_gpui::terminal::events::{
    OSC52_COOLDOWN, admit_osc52_clipboard_write, friendly_shell_name, normalize_shell_title,
    scan_osc7_cwd,
};
use sage_gpui::terminal::links::resolve_relative_path_with_cwd;
use sage_gpui::terminal::selection::{encode_mouse_for_mode, encode_wheel_for_mode};

#[test]
fn a1_a2_a6_a13_terminal_osc52_mouse_encoding_cwd_links_and_titles() {
    // A1 (N2): OSC 52 clipboard writes require visible + focused + active tab + 3s rate limit.
    let t0 = Instant::now();
    assert!(!admit_osc52_clipboard_write(false, true, true, None, t0));
    assert!(!admit_osc52_clipboard_write(true, false, true, None, t0));
    assert!(!admit_osc52_clipboard_write(true, true, false, None, t0));
    assert!(admit_osc52_clipboard_write(true, true, true, None, t0));
    assert!(!admit_osc52_clipboard_write(
        true,
        true,
        true,
        Some(t0),
        t0 + Duration::from_secs(1),
    ));
    assert!(admit_osc52_clipboard_write(
        true,
        true,
        true,
        Some(t0),
        t0 + OSC52_COOLDOWN,
    ));

    // A2 (N1): SGR encoding only when TermMode::SGR_MOUSE is set; legacy X10 otherwise; Shift bypasses wheel.
    let none = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..Default::default()
    };
    let sgr = encode_mouse_for_mode(
        TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE,
        0,
        4,
        2,
        true,
        none,
    );
    assert_eq!(sgr.as_deref(), Some(b"\x1b[<0;5;3M".as_slice()));

    let legacy_press = encode_mouse_for_mode(TermMode::MOUSE_REPORT_CLICK, 0, 4, 2, true, none);
    assert_eq!(
        legacy_press.as_deref(),
        Some(&[0x1b, b'[', b'M', 32, 37, 35][..])
    );
    let legacy_release = encode_mouse_for_mode(TermMode::MOUSE_REPORT_CLICK, 0, 4, 2, false, none);
    assert_eq!(
        legacy_release.as_deref(),
        Some(&[0x1b, b'[', b'M', 35, 37, 35][..])
    );
    assert_eq!(
        encode_mouse_for_mode(TermMode::MOUSE_REPORT_CLICK, 0, 250, 2, true, none),
        None
    );
    assert_eq!(
        encode_wheel_for_mode(
            TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE,
            true,
            4,
            2,
            shift
        ),
        None
    );

    // A6 (N6): OSC 7 cwd parsing rejects UNC and resolves relative paths against cwd before workspace root.
    let osc7_stream = b"prompt\x1b]7;file:///D:/Sage/apps/sage-gpui\x07more";
    let cwd = scan_osc7_cwd(osc7_stream).expect("valid local OSC 7 path");
    assert!(cwd.ends_with(Path::new("apps").join("sage-gpui")));
    let candidates = resolve_relative_path_with_cwd(
        Path::new("D:/Sage"),
        Some(Path::new("D:/Sage/apps/sage-gpui")),
        "src/lib.rs",
    );
    assert_eq!(candidates[0], "apps/sage-gpui/src/lib.rs");
    assert_eq!(candidates[1], "src/lib.rs");

    // A13: friendly shell names & raw exe-path OSC titles suppressed while meaningful titles kept.
    assert_eq!(friendly_shell_name("powershell.exe"), "PowerShell");
    assert_eq!(friendly_shell_name("pwsh.exe"), "PowerShell 7");
    assert_eq!(friendly_shell_name("cmd.exe"), "Command Prompt");
    assert_eq!(
        normalize_shell_title(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"),
        None
    );
    assert_eq!(
        normalize_shell_title("Administrator: Windows PowerShell"),
        None
    );
    assert_eq!(
        normalize_shell_title("cargo test -p sage-gpui").as_deref(),
        Some("cargo test -p sage-gpui")
    );
}

#[test]
fn a4_svg_external_references_and_executable_reveal_safety() {
    use sage_gpui::runtime::validate_safe_svg_bytes;

    // Safe local SVG with internal fragment href and url(#grad) succeeds alongside xmlns.
    assert!(validate_safe_svg_bytes(
        br##"<svg xmlns="http://www.w3.org/2000/svg"><defs><g id="a"/></defs><rect fill="url(#a)"/><use href="#a"/></svg>"##
    ).is_ok());

    // External file:, http:, https:, UNC, and CSS url(...) references are blocked fail-closed.
    for bad in [
        r##"<svg><use href="file:///C:/Windows/win.ini"/></svg>"##,
        r##"<svg><use xlink:href="https://evil.example/x.svg#a"/></svg>"##,
        r##"<svg><image href="\\server\share\x.png"/></svg>"##,
        r##"<svg style="background:url(http://evil.example/p.png)"/>"##,
        r##"<svg style="background:url(file:///etc/passwd)"/>"##,
    ] {
        assert!(
            validate_safe_svg_bytes(bad.as_bytes()).is_err(),
            "unsafe SVG must be rejected: {bad}"
        );
    }
}

#[test]
fn s117_s121_s123_s124_links_harness_tables_and_journal_errors() {
    use gpui_component::text::TableData;
    use sage_domain::harness::{HarnessBrand, HarnessDefinition, HarnessTransport};
    use sage_gpui::agent::error_format::format_turn_error;
    use sage_gpui::agent::md_links::{
        MarkdownLinkTarget, classify_markdown_link, table_needs_horizontal_scroll,
    };
    use sage_gpui::state::resolve_harness_id_for_binding;

    // S-117: workspace file/dir resolve cleanly; scratch UUIDs and non-existent paths are Dead.
    let tmp_root = std::env::temp_dir().join(format!("sage-s117-links-{}", uuid::Uuid::new_v4()));
    let sub = tmp_root.join("crates").join("demo");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(sub.join("lib.rs"), "fn main() {}\n").unwrap();
    let roots = vec![("r1".to_owned(), tmp_root.clone())];

    assert_eq!(
        classify_markdown_link("crates/demo/lib.rs:1", &roots, false),
        MarkdownLinkTarget::WorkspaceFile {
            root_id: "r1".to_owned(),
            rel_path: "crates/demo/lib.rs".to_owned(),
            line: Some(1),
        }
    );
    assert_eq!(
        classify_markdown_link("crates/demo", &roots, false),
        MarkdownLinkTarget::WorkspaceDir {
            root_id: "r1".to_owned(),
            rel_path: "crates/demo".to_owned(),
        }
    );
    assert_eq!(
        classify_markdown_link("https://example.com/docs", &roots, false),
        MarkdownLinkTarget::WebUrl("https://example.com/docs".to_owned())
    );
    let oversized_mailto = format!("mailto:user@example.com?body={}", "a".repeat(2050));
    for dead in [
        "8bb83247-11cb-4860-99f8-5fd8d921f8cd",
        "C:/Users/me/chat-workspaces/8bb83247-11cb-4860-99f8-5fd8d921f8cd",
        "crates/does-not-exist",
        "../outside.rs",
        "\\\\server\\share\\file.rs",
        "https://trusted.com@evil.com",
        "https://user:pass@evil.com/login",
        "https://@evil.com",
        "mailto:user@example.com\r\nBcc:evil@example.com",
        "mailto:user@example.com\n",
        "mailto:user@example.com\0hidden",
        "mailto:",
        oversized_mailto.as_str(),
    ] {
        assert_eq!(
            classify_markdown_link(dead, &roots, false),
            MarkdownLinkTarget::Dead,
            "dead link must not render clickable: {dead}"
        );
    }
    assert_eq!(
        classify_markdown_link("mailto:user@example.com?subject=Hi", &roots, false),
        MarkdownLinkTarget::WebUrl("mailto:user@example.com?subject=Hi".to_owned())
    );
    for bad in [
        "https://trusted.com@evil.com",
        "https://user:pass@evil.com",
        "https://@evil.com",
        "https://:pass@evil.com",
        "trusted.com@evil.com",
    ] {
        assert!(sage_gpui::browser::validate_and_normalize_url(bad).is_err());
    }
    assert!(sage_gpui::browser::validate_and_normalize_url("https://example.com/@user").is_ok());
    let _ = std::fs::remove_dir_all(&tmp_root);

    // S-121: binding IDs resolve to their owning harness so Pi chats never drift to Claude.
    let mk = |id: &str, binding: Option<&str>, brand: HarnessBrand| HarnessDefinition {
        id: id.to_owned(),
        name: id.to_owned(),
        description: String::new(),
        install_state: "available".to_owned(),
        source: "curated".to_owned(),
        transport: HarnessTransport::Acp,
        binding_id: binding.map(str::to_owned),
        account_model_discovery: false,
        access_modes: Vec::new(),
        version: None,
        version_checking: false,
        bound_version: None,
        characterisation: None,
        unavailable_reason: None,
        sign_in: None,
        brand: Some(brand),
        update: None,
        latest_version: None,
        requires_project_root: false,
        resolved_path: None,
        binary_source: None,
        install_command: None,
        update_command: None,
        minimum_version: None,
        config_dir_env_var: None,
    };
    let harnesses = vec![
        mk("claude-code", Some("claude-code-sdk"), HarnessBrand::Claude),
        mk("pi", None, HarnessBrand::Pi),
        mk("codex", Some("codex-app-server"), HarnessBrand::Codex),
    ];
    assert_eq!(
        resolve_harness_id_for_binding(&harnesses, "pi-rpc").as_deref(),
        Some("pi")
    );
    assert_eq!(
        resolve_harness_id_for_binding(&harnesses, "claude-agent-acp").as_deref(),
        Some("claude-code")
    );

    // S-123: wide tables advertise horizontal scrolling; compact 2-column tables stay clean.
    let narrow = TableData {
        headers: vec!["Key".into(), "Value".into()],
        rows: vec![vec!["a".into(), "1".into()]],
        markdown: String::new(),
        span: None,
    };
    assert!(!table_needs_horizontal_scroll(&narrow));
    let wide = TableData {
        headers: vec![
            "Binding crate".into(),
            "Harnesses".into(),
            "Transport & Wire Protocol".into(),
        ],
        rows: vec![vec![
            "sage-binding-claude".into(),
            "Claude Code (claude)".into(),
            "Stdio bidirectional stream-json (--permission-prompt-tool stdio --include-partial-messages)".into(),
        ]],
        markdown: String::new(),
        span: None,
    };
    assert!(table_needs_horizontal_scroll(&wide));

    // S-124: internal journal error gets plain user copy with raw text preserved in Details.
    let raw = "Durable adapter journal rejected the batch (class: scopeOrShape, resource: journal)";
    let formatted = format_turn_error(None, Some(raw), false, 1_000);
    assert_eq!(formatted.title, "Connection interrupted");
    assert_eq!(
        formatted.body.as_deref(),
        Some("The agent's connection reset mid-turn. Retry to continue.")
    );
    assert_eq!(formatted.details.as_deref(), Some(raw));
}
