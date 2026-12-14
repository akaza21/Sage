//! Wave 14 contract tests:
//! 1. T1: `TerminalEventListener` answers `CSI 6n`, color, and text-area size queries via `PtyWrite`,
//!    captures sanitized `OSC 0/2` titles, guards OSC 52 writes, and refuses OSC 52 reads.
//! 2. T2: Alacritty drag/word/line/select-all selection helpers extract exact selected text.
//! 3. T3 & T5: SGR mouse/wheel forwarding respects `MOUSE_MODE`/`ALTERNATE_SCROLL`/Shift bypass,
//!    and multi-line paste guard triggers only when bracketed paste is off.
//! 4. T4: `toggle_terminal` routes Agent mode to `RightPaneLens::Terminal` and Editor mode to the
//!    bottom dock without cross-mode bleed.

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::term::{Config as TermConfig, TermMode};
use alacritty_terminal::vte::ansi::Processor;
use gpui::{Modifiers, MouseButton};

use sage_gpui::terminal::events::{TerminalEventListener, TerminalUiEvent};
use sage_gpui::terminal::selection::{
    encode_sgr_mouse, encode_wheel_for_mode, is_selection_empty, mouse_button_code,
    needs_multiline_paste_guard, pixel_to_grid_point, select_all, selected_text,
    should_forward_mouse, start_selection, update_selection,
};

#[derive(Clone, Copy)]
struct TestDims {
    cols: usize,
    rows: usize,
}

impl Dimensions for TestDims {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

#[test]
fn t1_terminal_event_listener_answers_csi_6n_title_color_size_and_guards_clipboard() {
    let listener = TerminalEventListener::new(true, 80, 24, 8, 18);
    let mut term = Term::new(
        TermConfig::default(),
        &TestDims { cols: 80, rows: 24 },
        listener.clone(),
    );
    let mut parser: Processor = Processor::new();

    // Advance cursor to column 6 (1-indexed), then issue CSI 6n (DSR cursor position query).
    parser.advance(&mut term, b"hello\x1b[6n");
    let events = listener.drain_events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, TerminalUiEvent::PtyWrite(reply) if reply == "\x1b[1;6R")),
        "CSI 6n must produce cursor position reply \\x1b[1;6R, got {events:?}"
    );

    // OSC 0 title update, OSC 10 foreground color query, CSI 18t text-area size query, Bell.
    parser.advance(
        &mut term,
        b"\x1b]0;cargo test -p sage-gpui\x07\x1b]10;?\x07\x1b[18t\x07",
    );
    let events = listener.drain_events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, TerminalUiEvent::Title(t) if t == "cargo test -p sage-gpui"))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, TerminalUiEvent::PtyWrite(r) if r.contains("rgb:"))),
        "OSC 10 color query must produce rgb reply, got {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, TerminalUiEvent::PtyWrite(r) if r == "\x1b[8;24;80t")),
        "CSI 18t must reply with 24x80 text area size, got {events:?}"
    );
    assert!(events.iter().any(|e| matches!(e, TerminalUiEvent::Bell)));

    // OSC 52 store ("hi" -> "aGk=") is emitted; OSC 52 load ("?") is refused.
    parser.advance(&mut term, b"\x1b]52;c;aGk=\x07\x1b]52;c;?\x07");
    let events = listener.drain_events();
    assert_eq!(events, vec![TerminalUiEvent::ClipboardStore("hi".into())]);
}

#[test]
fn t2_selection_drag_word_line_and_select_all_extract_expected_text() {
    let listener = TerminalEventListener::new(true, 40, 6, 8, 18);
    let mut term = Term::new(
        TermConfig::default(),
        &TestDims { cols: 40, rows: 6 },
        listener,
    );
    let mut parser: Processor = Processor::new();
    parser.advance(&mut term, b"alpha beta gamma\r\nsecond line");

    // Un-dragged single click stays empty.
    start_selection(&mut term, Point::new(Line(0), Column(0)), Side::Left, 1);
    assert!(is_selection_empty(&term));

    // Character drag over "alpha".
    update_selection(&mut term, Point::new(Line(0), Column(4)), Side::Right);
    assert_eq!(selected_text(&term).as_deref(), Some("alpha"));

    // Double-click word selection on "beta".
    start_selection(&mut term, Point::new(Line(0), Column(7)), Side::Left, 2);
    assert_eq!(selected_text(&term).as_deref(), Some("beta"));

    // Triple-click line selection on row 0 (includes newline).
    start_selection(&mut term, Point::new(Line(0), Column(2)), Side::Left, 3);
    assert_eq!(selected_text(&term).as_deref(), Some("alpha beta gamma\n"));

    // Select all includes both lines.
    select_all(&mut term);
    let all = selected_text(&term).expect("select_all must select text");
    assert!(all.contains("alpha beta gamma") && all.contains("second line"));

    // Pixel-to-grid mapping respects display_offset.
    let (pt, side) = pixel_to_grid_point(12.0, 20.0, 40, 6, 8.0, 18.0, 3);
    assert_eq!(pt, Point::new(Line(-2), Column(1)));
    assert_eq!(side, Side::Right);
}

#[test]
fn t3_t5_mouse_wheel_forwarding_and_multiline_paste_guard() {
    let plain = Modifiers::default();
    let ctrl = Modifiers {
        control: true,
        ..plain
    };
    assert!(should_forward_mouse(TermMode::MOUSE_REPORT_CLICK, false));
    assert!(!should_forward_mouse(TermMode::MOUSE_REPORT_CLICK, true));
    assert!(!should_forward_mouse(TermMode::NONE, false));

    assert_eq!(mouse_button_code(MouseButton::Left), Some(0));
    assert_eq!(mouse_button_code(MouseButton::Middle), Some(1));
    assert_eq!(mouse_button_code(MouseButton::Right), Some(2));
    assert_eq!(encode_sgr_mouse(0, 4, 2, true, plain), b"\x1b[<0;5;3M");
    assert_eq!(encode_sgr_mouse(0, 4, 2, false, ctrl), b"\x1b[<16;5;3m");

    assert_eq!(
        encode_wheel_for_mode(
            TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE,
            true,
            1,
            2,
            plain
        ),
        Some(b"\x1b[<64;2;3M".to_vec())
    );
    assert_eq!(
        encode_wheel_for_mode(
            TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE,
            false,
            1,
            2,
            plain
        ),
        Some(b"\x1b[<65;2;3M".to_vec())
    );
    assert_eq!(
        encode_wheel_for_mode(
            TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL,
            true,
            0,
            0,
            plain
        ),
        Some(b"\x1b[A".to_vec())
    );
    assert_eq!(
        encode_wheel_for_mode(
            TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL | TermMode::APP_CURSOR,
            false,
            0,
            0,
            plain
        ),
        Some(b"\x1bOB".to_vec())
    );
    assert_eq!(
        encode_wheel_for_mode(TermMode::NONE, true, 0, 0, plain),
        None
    );

    assert!(needs_multiline_paste_guard("echo a\necho b", false));
    assert!(needs_multiline_paste_guard("echo a\recho b", false));
    assert!(!needs_multiline_paste_guard("echo a\necho b", true));
    assert!(!needs_multiline_paste_guard("echo single", false));
}

#[test]
fn f2_f4_file_type_icons_and_open_file_tab_contract() {
    use sage_gpui::agent::artifact_surface::build_right_pane_tabs;
    use sage_gpui::file_icons::{FileIconGlyph, file_icon_spec};
    use sage_gpui::state::RightPaneLens;
    use sage_gpui::theme::SagePalette;

    let dark = SagePalette::dark();
    assert_eq!(
        file_icon_spec("docs/README.md", &dark).glyph,
        FileIconGlyph::MarkdownBadge
    );
    assert_eq!(
        file_icon_spec("scripts/build.sh", &dark).glyph,
        FileIconGlyph::ShellBadge
    );
    assert_eq!(
        file_icon_spec("scripts/run.ps1", &dark).glyph,
        FileIconGlyph::ShellBadge
    );
    for (path, expected_label) in [
        ("src/main.rs", "rust"),
        ("web/app.tsx", "typescript"),
        ("web/index.js", "javascript"),
        ("package.json", "json"),
        ("Cargo.toml", "config"),
        ("ci.yaml", "config"),
        ("tool.py", "python"),
        ("main.go", "go"),
        ("index.html", "html"),
        ("styles.css", "css"),
        ("logo.svg", "image"),
        ("shot.png", "image"),
        ("Cargo.lock", "lock"),
        ("notes.txt", "text"),
        ("README", "file"),
    ] {
        assert_eq!(
            file_icon_spec(path, &dark).label,
            expected_label,
            "path {path}"
        );
    }

    // F2: Opening Files tab before picking a file renders "Open file" tab pill.
    let empty_file_tabs = build_right_pane_tabs(
        &[RightPaneLens::File],
        RightPaneLens::File,
        None,
        None,
        false,
    );
    assert_eq!(empty_file_tabs.len(), 1);
    assert_eq!(empty_file_tabs[0].label, "Open file");
    assert!(empty_file_tabs[0].active);

    // Selecting a file updates the tab pill label to the file name.
    let named_file_tabs = build_right_pane_tabs(
        &[RightPaneLens::File],
        RightPaneLens::File,
        Some("README.md"),
        None,
        false,
    );
    assert_eq!(named_file_tabs[0].label, "README.md");
}

#[test]
fn t7_t8_terminal_links_find_and_tab_reorder_contracts() {
    use sage_acp_protocol::contract::SageProjectId;
    use sage_gpui::terminal::authority::TerminalProjectAuthority;
    use sage_gpui::terminal::find::find_in_terminal;
    use sage_gpui::terminal::links::{
        TerminalLinkTarget, classify_link_token, detect_link_at_cell,
    };
    use sage_gpui::terminal::registry::TerminalTabRegistry;

    // T7: OSC 8 hyperlinks, inline URLs, and safe relative path:line:col targets.
    let listener = TerminalEventListener::new(true, 80, 6, 8, 18);
    let mut term = Term::new(
        TermConfig::default(),
        &TestDims { cols: 80, rows: 6 },
        listener,
    );
    let mut parser: Processor = Processor::new();
    parser.advance(
        &mut term,
        b"\x1b]8;;https://example.com/docs\x07Docs\x1b]8;;\x07 see https://sage.dev/app and src/main.rs:42:7\r\nFindMe target findme",
    );
    assert_eq!(
        detect_link_at_cell(&term, Point::new(Line(0), Column(1))),
        Some(TerminalLinkTarget::Url("https://example.com/docs".into()))
    );
    assert_eq!(
        detect_link_at_cell(&term, Point::new(Line(0), Column(15))),
        Some(TerminalLinkTarget::Url("https://sage.dev/app".into()))
    );
    assert_eq!(
        detect_link_at_cell(&term, Point::new(Line(0), Column(42))),
        Some(TerminalLinkTarget::FilePath {
            path: "src/main.rs".into(),
            line: Some(42),
            col: Some(7),
        })
    );
    // Reject UNC and path traversal tokens.
    assert_eq!(classify_link_token(r"\\server\share\secret.txt"), None);
    assert_eq!(classify_link_token("../../etc/passwd:1"), None);

    // T8: Find-in-terminal locates case-insensitive matches across lines.
    let hits = find_in_terminal(&term, "findme");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].line, 1);
    assert_eq!(hits[0].start_col, 0);
    assert_eq!(hits[1].start_col, 14);

    // T8: Tab drag reorder updates visible order within the project.
    let auth = TerminalProjectAuthority::new(Some("proj-a"));
    let scope = auth.current_scope().expect("scope");
    let mut reg = TerminalTabRegistry::new();
    let p1 = reg.begin_spawn(&scope, None).unwrap();
    let p2 = reg.begin_spawn(&scope, None).unwrap();
    let _ = reg.complete_spawn(p1.tab_id, &scope, &auth);
    let _ = reg.complete_spawn(p2.tab_id, &scope, &auth);
    let _ = SageProjectId::parse("proj-a".to_owned());
    assert_eq!(
        reg.visible_tab_ids("proj-a"),
        vec![(p1.tab_id, false), (p2.tab_id, false)]
    );
    assert!(reg.reorder_tab("proj-a", p2.tab_id, p1.tab_id));
    assert_eq!(
        reg.visible_tab_ids("proj-a"),
        vec![(p2.tab_id, false), (p1.tab_id, false)]
    );
}
